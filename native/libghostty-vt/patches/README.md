# Patches on the pinned libghostty-vt

Applied in name order on the revision in `../VERSION` by `apps/web/scripts/build-libghostty-wasm.sh` and by
`native/libghostty-vt/scripts/build-libghostty-android.sh`. Each carries its own tests; run them with
`apps/web/scripts/build-libghostty-wasm.sh --test`.

| Patch | What it fixes |
|---|---|
| `0001-erase-ends-soft-wrap` | `EL 0` from the first column, `EL 2`, `ED 1` and `ED 2` left the erased row joined to its neighbours, so selection and reflow glued unrelated lines together. Rows with protected cells keep their wrap |
| `0002-scroll-clear-keeps-cursor-refs` | `CSI 22 J`, and `CSI 2 J` at a shell prompt, can move the cursor to another page. Its style and OSC 8 link ids then belonged to the old page: the next character could trap or show another link |
| `0003-kitty-graphics-count-caps` | Images were only bounded by bytes. At most 4096 images and 4096 placements per screen, oldest unused image first, and 32 MiB for library builds |
| `0004-wasm-memory-maximum` | The WASM memory has a maximum of 64 MiB |
| `0005-kitty-graphics-in-wasm` | Kitty graphics works in the WASM build, for pixels sent in the terminal itself, with at most 8 MiB per image. For every build: an image of billions of rows no longer moves the cursor row by row for minutes, a reset keeps the storage limits, replaced and evicted placements release their pins, and refused data ends its image |

The shipped Android library was built before these patches existed; they reach it with its next build. iOS uses
another fork and does not have them.
