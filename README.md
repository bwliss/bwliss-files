<p align="center"><img src="docs/assets/net.buwryy.bwliss-files.svg" width="128" alt=""></p>
<h1 align="center">Bwliss Files</h1>
<p align="center">The Bwliss file manager and file chooser.</p>

<p align="center">
  <a href="https://github.com/bwliss/bwliss-files/blob/main/Cargo.toml">
    <picture>
      <source media="(prefers-color-scheme: dark)" srcset="https://shieldcn.dev/badge/version-v0.1.0.svg?variant=secondary&size=sm&mode=dark&logo=git">
      <img alt="Version" src="https://shieldcn.dev/badge/version-v0.1.0.svg?variant=secondary&size=sm&mode=light&logo=git">
    </picture>
  </a>
  <a href="https://github.com/bwliss/bwliss-files/actions/workflows/ci.yml">
    <picture>
      <source media="(prefers-color-scheme: dark)" srcset="https://shieldcn.dev/github/bwliss/bwliss-files/ci.svg?workflow=ci.yml&branch=main&variant=secondary&size=sm&mode=dark">
      <img alt="GitHub Actions CI" src="https://shieldcn.dev/github/bwliss/bwliss-files/ci.svg?workflow=ci.yml&branch=main&variant=secondary&size=sm&mode=light">
    </picture>
  </a>
  <a href="LICENSE">
    <picture>
      <source media="(prefers-color-scheme: dark)" srcset="https://shieldcn.dev/badge/license-MPL--2.0.svg?variant=secondary&size=sm&mode=dark&logo=lu:scale">
      <img alt="License" src="https://shieldcn.dev/badge/license-MPL--2.0.svg?variant=secondary&size=sm&mode=light&logo=lu:scale">
    </picture>
  </a>
</p>

Run `bwliss-files ~/Documents` in a Wayland session. Open a path with Ctrl+L or filter the current folder with Ctrl+F. Files has tabs, list and grid views, previews, drag and drop, and trash.

Bwliss uses Files for the XDG FileChooser portal. Build the app from the [Bwliss workspace](https://github.com/bwliss/bwliss) with `cargo build --locked -p bwliss-files`.
