//! The catalog: answers at once, refreshes in the background, fetches
//! once for many callers, and survives a restart.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use futures::future::BoxFuture;
use model_discovery::{Catalog, Endpoint, Fetch, FetchError, Files, Health, ModelInfo, Storage};
use tokio::sync::Semaphore;

/// A fetch in memory that counts its calls and answers only when the test
/// lets it, one permit per answer.
#[derive(Clone)]
struct Gated {
    calls: Arc<AtomicUsize>,
    gate: Arc<Semaphore>,
    answer: Arc<Mutex<Result<Vec<ModelInfo>, FetchError>>>,
}

impl Gated {
    fn new(ids: &[&str]) -> Self {
        Self {
            calls: Arc::default(),
            gate: Arc::new(Semaphore::new(0)),
            answer: Arc::new(Mutex::new(Ok(models(ids)))),
        }
    }

    fn calls(&self) -> usize {
        self.calls.load(Ordering::SeqCst)
    }

    fn release(&self, answers: usize) {
        self.gate.add_permits(answers);
    }

    fn answer(&self, answer: Result<Vec<ModelInfo>, FetchError>) {
        *self.answer.lock().unwrap() = answer;
    }
}

impl Fetch for Gated {
    fn fetch(&self, _: &Endpoint) -> BoxFuture<'static, Result<Vec<ModelInfo>, FetchError>> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        let this = self.clone();
        Box::pin(async move {
            this.gate.acquire().await.unwrap().forget();
            this.answer.lock().unwrap().clone()
        })
    }
}

fn models(ids: &[&str]) -> Vec<ModelInfo> {
    ids.iter().copied().map(ModelInfo::new).collect()
}

fn ids(models: &[ModelInfo]) -> Vec<&str> {
    models.iter().map(|m| m.id.as_str()).collect()
}

fn endpoint() -> Endpoint {
    Endpoint::new("https://api.example.com/v1", None)
}

const DAY: Duration = Catalog::DEFAULT_TTL;

#[tokio::test]
async fn a_listing_answers_at_once_and_a_watcher_is_told_when_a_fresh_one_arrives() {
    let fetch = Gated::new(&["a", "b"]);
    let catalog = Catalog::new(fetch.clone(), DAY);
    let listing = catalog.listing(&endpoint());
    assert!(listing.models.is_empty());
    assert_eq!(listing.fetched_at, None);
    assert_eq!(listing.endpoint, endpoint());

    let mut watcher = catalog.watch(&endpoint());
    let refresh = tokio::spawn(catalog.refresh(&endpoint()));
    watcher.changed().await.unwrap();
    assert!(watcher.borrow_and_update().refreshing);
    // Still answers at once, with what it had.
    assert!(catalog.listing(&endpoint()).models.is_empty());

    let before = SystemTime::now();
    fetch.release(1);
    watcher.changed().await.unwrap();
    let fresh = watcher.borrow_and_update().clone();
    assert!(!fresh.refreshing);
    assert_eq!(fresh.health(), Health::Healthy);
    assert_eq!(ids(&fresh.models), ["a", "b"]);
    assert!(fresh.fetched_at.unwrap() >= before);
    assert_eq!(refresh.await.unwrap(), fresh);
    assert_eq!(catalog.listing(&endpoint()), fresh);
}

#[tokio::test]
async fn many_refreshes_at_once_make_one_fetch() {
    let fetch = Gated::new(&["a"]);
    let catalog = Catalog::new(fetch.clone(), DAY);
    let first = tokio::spawn(catalog.refresh(&endpoint()));
    tokio::task::yield_now().await;
    // A clone is the same catalog, and a final `/` the same endpoint.
    let other = catalog.clone();
    let slashed = Endpoint::new("https://api.example.com/v1/", None);
    let second = tokio::spawn(other.refresh(&slashed));
    tokio::task::yield_now().await;
    fetch.release(1);
    let (first, second) = (first.await.unwrap(), second.await.unwrap());
    assert_eq!(fetch.calls(), 1);
    assert_eq!(first, second);
    assert_eq!(ids(&first.models), ["a"]);
}

#[tokio::test]
async fn a_failed_refresh_keeps_the_list_it_had() {
    let fetch = Gated::new(&["a"]);
    let catalog = Catalog::new(fetch.clone(), DAY);
    fetch.release(2);
    let good = catalog.refresh(&endpoint()).await;
    let failure = FetchError::Transport {
        url: endpoint().url("models"),
        detail: "offline".into(),
    };
    fetch.answer(Err(failure.clone()));
    let failed = catalog.refresh(&endpoint()).await;
    assert_eq!(failed.error(), Some(&failure));
    assert_eq!(failed.models, good.models);
    assert_eq!(failed.fetched_at, good.fetched_at);
}

#[tokio::test]
async fn a_refresh_dropped_midway_leaves_the_next_one_free_to_fetch() {
    let fetch = Gated::new(&["a"]);
    let catalog = Catalog::new(fetch.clone(), DAY);
    let abandoned = tokio::spawn(catalog.refresh(&endpoint()));
    tokio::task::yield_now().await;
    assert!(catalog.listing(&endpoint()).refreshing);
    abandoned.abort();
    assert!(abandoned.await.unwrap_err().is_cancelled());
    assert!(!catalog.listing(&endpoint()).refreshing);
    fetch.release(1);
    let listing = catalog.refresh(&endpoint()).await;
    assert_eq!(fetch.calls(), 2);
    assert_eq!(ids(&listing.models), ["a"]);
}

#[tokio::test]
async fn only_stale_lists_are_refreshed() {
    let fetch = Gated::new(&["a"]);
    let other = Endpoint::new("http://localhost:11434/v1", None);
    let catalog = Catalog::new(fetch.clone(), DAY);
    fetch.release(10);
    catalog.refresh(&endpoint()).await;
    catalog.refresh_stale(&[endpoint(), other.clone()]).await;
    // Only the never-fetched one.
    assert_eq!(fetch.calls(), 2);
    assert_eq!(ids(&catalog.listing(&other).models), ["a"]);

    let impatient = Catalog::new(fetch.clone(), Duration::ZERO);
    impatient.refresh_stale(&[endpoint()]).await;
    impatient.refresh_stale(&[endpoint()]).await;
    assert_eq!(fetch.calls(), 4);
}

#[test]
fn a_list_is_stale_once_it_is_as_old_as_the_ttl() {
    let catalog = Catalog::new(Gated::new(&[]), DAY);
    let mut listing = catalog.listing(&endpoint());
    let now = SystemTime::UNIX_EPOCH + DAY * 100;
    assert!(listing.is_stale(DAY, now));
    listing.fetched_at = Some(now - DAY + Duration::from_secs(1));
    assert!(!listing.is_stale(DAY, now));
    listing.fetched_at = Some(now - DAY);
    assert!(listing.is_stale(DAY, now));
}

#[test]
fn a_refresh_can_run_on_another_thread() {
    let fetch = Gated::new(&["a"]);
    let catalog = Catalog::new(fetch.clone(), DAY);
    let refresh = catalog.refresh(&endpoint());
    fetch.release(1);
    let listing = std::thread::spawn(move || {
        tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap()
            .block_on(refresh)
    })
    .join()
    .unwrap();
    assert_eq!(catalog.listing(&endpoint()), listing);
}

#[tokio::test]
async fn a_saved_catalog_starts_the_next_run_with_its_lists_and_their_times() {
    let folder = tempfile::tempdir().unwrap();
    let files = Files::new(
        folder.path().join("models.yaml"),
        folder.path().join("catalog.json"),
    );
    let fetch = Gated::new(&["a", "b"]);
    let catalog = Catalog::new(fetch.clone(), DAY);
    // Nothing saved yet is an empty catalog.
    catalog.restore(files.load_catalog().unwrap());
    fetch.release(1);
    let fetched = catalog.refresh(&endpoint()).await;
    files.save_catalog(&catalog.snapshot()).unwrap();

    let next = Catalog::new(Gated::new(&[]), DAY);
    next.restore(files.load_catalog().unwrap());
    let loaded = next.listing(&endpoint());
    assert_eq!(loaded.models, fetched.models);
    assert_eq!(loaded.fetched_at, fetched.fetched_at);
    assert_eq!(loaded.endpoint, fetched.endpoint);
    // Health is this run's: nothing has been asked yet.
    assert_eq!(loaded.health(), Health::Unchecked);

    // A saved list never replaces a newer one.
    let newer = Gated::new(&["c"]);
    let fresh = Catalog::new(newer.clone(), DAY);
    newer.release(1);
    fresh.refresh(&endpoint()).await;
    fresh.restore(files.load_catalog().unwrap());
    assert_eq!(ids(&fresh.listing(&endpoint()).models), ["c"]);
}

#[tokio::test]
async fn an_endpoint_that_worked_and_then_fails_has_gone_down_but_keeps_its_list() {
    let fetch = Gated::new(&["a"]);
    let catalog = Catalog::new(fetch.clone(), DAY);
    assert_eq!(catalog.listing(&endpoint()).health(), Health::Unchecked);
    fetch.release(3);
    let up = catalog.refresh(&endpoint()).await;
    assert_eq!(up.health(), Health::Healthy);
    assert!(!up.has_gone_down());

    fetch.answer(Err(FetchError::Transport {
        url: endpoint().url("models"),
        detail: "connection refused".into(),
    }));
    let down = catalog.refresh(&endpoint()).await;
    assert_eq!(down.health(), Health::Unreachable);
    assert!(down.has_gone_down());
    assert_eq!(ids(&down.models), ["a"]);
    assert!(down.check.unwrap().at >= up.check.unwrap().at);

    fetch.answer(Ok(models(&["a", "b"])));
    let back = catalog.refresh(&endpoint()).await;
    assert_eq!(back.health(), Health::Healthy);
    assert_eq!(back.error(), None);
}

#[tokio::test]
async fn an_endpoint_that_never_worked_has_not_gone_down() {
    let fetch = Gated::new(&[]);
    fetch.answer(Err(FetchError::Status {
        url: endpoint().url("models"),
        status: 401,
        body: "invalid x-api-key".into(),
    }));
    fetch.release(1);
    let catalog = Catalog::new(fetch, DAY);
    let listing = catalog.refresh(&endpoint()).await;
    assert_eq!(listing.health(), Health::AuthFailed);
    assert!(!listing.has_gone_down());
}

#[test]
fn a_failure_says_what_kind_of_trouble_the_endpoint_is_in() {
    let url = || endpoint().url("models");
    let status = |status| FetchError::Status {
        url: url(),
        status,
        body: String::new(),
    };
    let cases = [
        (
            FetchError::MissingKey("K".parse().unwrap()),
            Health::AuthFailed,
        ),
        (status(401), Health::AuthFailed),
        (status(403), Health::AuthFailed),
        (status(503), Health::Unreachable),
        (status(404), Health::Broken),
        (
            FetchError::Decode {
                url: url(),
                detail: String::new(),
            },
            Health::Broken,
        ),
    ];
    for (error, health) in cases {
        assert_eq!(error.health(), health, "{error}");
    }
}

#[tokio::test]
async fn a_model_the_list_lacks_is_a_warning_with_the_list_s_age() {
    use model_discovery::Vetting;
    let fetch = Gated::new(&["a"]);
    let catalog = Catalog::new(fetch.clone(), DAY);
    assert_eq!(catalog.listing(&endpoint()).vet("a"), Vetting::Unknown);
    fetch.release(1);
    let listing = catalog.refresh(&endpoint()).await;
    assert_eq!(listing.vet("a"), Vetting::Listed);
    assert_eq!(
        listing.vet("gone"),
        Vetting::NotListed {
            fetched_at: listing.fetched_at.unwrap()
        }
    );
}
