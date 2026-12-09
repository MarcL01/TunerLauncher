# Design notes

Design documents for TunerLauncher live here.

| Topic | Summary |
|---|---|
| Installer unpacking | `engine/unpack` reads installers statically and never executes them. Supported: Advanced Installer bundles, MSI (with embedded MSZIP/stored cabinets), 7z (LZMA/LZMA2/BCJ), Inno Setup 6.x (unencrypted). Unsupported variants fail with a named reason. Contents are verified while extracting (cabinet block checksums, Inno SHA-1/SHA-256), and entries with unsafe or duplicate paths are skipped and listed in the extraction summary. |
