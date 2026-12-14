#!/bin/sh
# Make the "Free Agent Dev" code-signing certificate, once per Mac.
#
# Cargo gives each build a new ad-hoc signature, so the Keychain treats
# every rebuild as a new app and asks for your password again even after
# "Always Allow". Signed with this certificate (see sign-and-run.sh, which
# .cargo/config.toml makes cargo's runner), a rebuild keeps its identity
# and the grant sticks.
#
# The certificate is self-signed and trusted for code signing by your user
# account only. macOS asks for your password to trust it, and codesign may
# ask once to use its key: choose "Always Allow". To undo, delete "Free
# Agent Dev" from the login keychain in Keychain Access.
set -eu

identity="Free Agent Dev"
keychain="$HOME/Library/Keychains/login.keychain-db"

if security find-identity -v -p codesigning | grep -q "\"$identity\""; then
    echo "$identity is already set up."
    exit 0
fi

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

cat > "$work/cert.conf" <<CONF
[req]
distinguished_name = name
x509_extensions = ext
prompt = no
[name]
CN = $identity
[ext]
basicConstraints = critical, CA:false
keyUsage = critical, digitalSignature
extendedKeyUsage = critical, codeSigning
CONF

# /usr/bin/openssl is macOS's LibreSSL, whose PKCS #12 files `security`
# can import (OpenSSL 3's default encryption it cannot).
/usr/bin/openssl req -x509 -newkey rsa:2048 -nodes -days 3650 \
    -config "$work/cert.conf" -keyout "$work/key.pem" -out "$work/cert.pem" 2>/dev/null
/usr/bin/openssl pkcs12 -export -inkey "$work/key.pem" -in "$work/cert.pem" \
    -name "$identity" -out "$work/identity.p12" -passout pass:free-agent
security import "$work/identity.p12" -k "$keychain" -P free-agent -T /usr/bin/codesign
security add-trusted-cert -r trustRoot -p codeSign -k "$keychain" "$work/cert.pem"

echo "$identity is ready: cargo now signs what it runs with it."
