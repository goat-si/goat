# Offer Sign in with Apple on iOS

- Issues [#5769](https://github.com/goat-si/goat/issues/5769) and [#5770](https://github.com/goat-si/goat/issues/5770). Reported build `41e5670357fad55acd4e924e289dfd165220ade7`. Implementation baseline `dda50f1b054158d6045c61f559c3b6ac07c5fecd`.
- The first-run iOS card offers the native Apple button where AuthenticationServices is available. The request uses separate random state and nonce values. The Pen client exchanges the Apple credential through its existing signed endpoint and verifies its assertion before the mobile session consumes the result. The Google waiting and pause cards keep their actions and omit the internal device user code.
- Tests exercise the mobile session bootstrap, browser-code omission, Apple cancellation, state checking, and Pen's verified account result against the local login fixture. Go verification covers Pen mobile and login plus the mobile bridge.
- NOT RUN: iOS Release Hermes fresh install and screenshot, live Apple authorization or production sign-in, Cargo tests and Clippy for this Go and TypeScript diff. Codex is excluded by the E2E instructions.
