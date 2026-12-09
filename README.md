# TunerLauncher

TunerLauncher turns Windows engine-tuning software into native Apple Silicon
Mac apps. You point it at the vendor's Windows installer, which you download
yourself. It unpacks the installer without running it and converts each program
inside to a native `.app`. The Windows USB drivers are replaced by user-space
Mac bridges.

The first targets are **Haltech NSP** and **Holley EFI V6**.

> **No vendor software is ever included in, or distributed by, this project.**
> Users supply their own installers, and conversion happens entirely on their Mac.

## Repository layout

| Path | What lives there |
|---|---|
| `engine/unpack` | `tl-unpack`: static readers for Windows installer formats (Advanced Installer, MSI + cabinet, 7z, Inno Setup 6.x) |
| `engine/tlconvert` | `tlconvert`: command-line front end for the engine |
| `scripts/` | Developer and CI scripts (`check.sh` runs everything CI runs) |
| `docs/` | Design notes |

More components (the Windows-API layer, device bridges, the x86 translator and
the SwiftUI app) will be added as the project grows; see `docs/` for the plan.

## Building and testing

You need a recent stable Rust toolchain (the exact channel is pinned in
`rust-toolchain.toml`) and [`cargo-deny`](https://github.com/EmbarkStudios/cargo-deny)
for the license check.

```sh
scripts/check.sh          # format, lint, test, license and repo-hygiene checks
cargo run -p tlconvert -- inspect path/to/installer.exe
cargo run -p tlconvert -- extract path/to/installer.exe out/
```

### Tests against real vendor installers

Unit tests use small synthetic fixtures generated at test time. To also run the
integration tests against real installers you downloaded yourself, point these
environment variables at them:

```sh
export TL_HALTECH_INSTALLER=/path/to/NexusInstallPackageWeb_v1.58.2.exe
export TL_HOLLEY_INSTALLER="/path/to/Holley EFI V6 Setup.exe"
cargo test -p tl-unpack --test vendor_installers -- --nocapture
```

These tests are skipped when the variables are not set. **Never commit vendor
installers or anything extracted from them.** `.gitignore` and
`scripts/check-repo-hygiene.sh` both guard against it.

## License

Licensed under either of

- Apache License, Version 2.0 ([LICENSE-APACHE](LICENSE-APACHE) or <https://www.apache.org/licenses/LICENSE-2.0>)
- MIT license ([LICENSE-MIT](LICENSE-MIT) or <https://opensource.org/licenses/MIT>)

at your option.

Unless you explicitly state otherwise, any contribution intentionally submitted
for inclusion in this work, as defined in the Apache-2.0 license, shall be dual
licensed as above, without any additional terms or conditions.

Every dependency must be permissively licensed (MIT, Apache-2.0, BSD, ISC, Zlib,
and similar). Copyleft dependencies are rejected by `deny.toml` in CI.
