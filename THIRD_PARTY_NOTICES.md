# Third-party notices

`stepwright` itself is MIT (see [`LICENSE`](LICENSE)). It builds against the following, whose
licenses are reproduced or preserved as noted.

## Rune (MIT)

Linked as a dependency from `https://github.com/anomalyco/rune` at the revision pinned in
`Cargo.toml`. Not vendored: the sources are fetched by Cargo, not redistributed here. Its full
license text also sits beside those sources as `LICENSE`.

```
MIT License

Copyright (c) 2026 Anomaly

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
```

## The patched crates under `vendor/`

Rune ships patched copies of six crates, and a dependency's `[patch]` does not apply to the
workspace that depends on it, so those copies are **redistributed here** under `vendor/<crate>/`
at the same versions and with the same patches as the Rune revision above. Each keeps its own
license files in place:

| crate | version | license | license files |
|---|---|---|---|
| `wgpu-hal` | 30.0.1 | MIT OR Apache-2.0 | `vendor/wgpu-hal/LICENSE.MIT`, `LICENSE.APACHE` |
| `winit` | 0.30.13 | Apache-2.0 | `vendor/winit/LICENSE` |
| `sctk-adwaita` | 0.10.1 | MIT | `vendor/sctk-adwaita/LICENSE` |
| `parley_engine` | 0.12.0 | Apache-2.0 OR MIT | `vendor/parley_engine/LICENSE-APACHE`, `LICENSE-MIT` |
| `accesskit_windows` | 0.35.2 | MIT OR Apache-2.0 | `vendor/accesskit_windows/LICENSE-MIT`, `LICENSE-APACHE` |
| `accesskit_macos` | 0.27.2 | MIT OR Apache-2.0 | `vendor/accesskit_macos/LICENSE-MIT`, `LICENSE-APACHE` |

`accesskit_windows` and `accesskit_macos` upstream do not ship license files beside those crates,
so the standard MIT and Apache-2.0 texts were added from
`https://github.com/AccessKit/accesskit` (`LICENSE-MIT`, `LICENSE-APACHE`) purely to satisfy
attribution.

Everything else the build pulls in comes from crates.io under its own license; those sources are
Cargo's cache and are not redistributed here.

## Not a dependency

The `opencode` CLI is invoked as a subprocess, not linked. Node is required to run
`engine/runner.mjs` and is likewise only invoked.
