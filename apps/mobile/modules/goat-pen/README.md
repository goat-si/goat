# GOAT Pen native bridge

Build the vendored artifacts from this source with `PATH="$HOME/go/bin:$PATH" scripts/build-pen-mobile.sh ios` on macOS or `scripts/build-pen-mobile.sh android` on lidge. EAS builders need Go and gomobile to build the appropriate artifact, or must receive the prebuilt artifact. Neither artifact is committed. Pairing streams stay open until closed and support sequential HTTP requests via `pairRequest`.
