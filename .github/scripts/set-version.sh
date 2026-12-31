#!/usr/bin/env bash
set -euo pipefail

version=${1:?Missing release version}
[[ $version =~ ^[0-9]+\.[0-9]+\.[0-9]+(-beta\.[0-9]+)?$ ]]

# Cargo requires matching prerelease versions on internal dependencies.
sed -i.bak -E \
  -e "/^\[workspace.package\]/,/^\[workspace.dependencies\]/s/^version = .*/version = \"$version\"/" \
  -e "s/^(throw-trace-[a-z]+ = \{ version = )\"[^\"]+\"/\\1\"$version\"/" Cargo.toml
rm Cargo.toml.bak
cargo update --workspace
