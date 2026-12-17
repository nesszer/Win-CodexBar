# Winget release step

- Update Winget as a normal release step, after the GitHub release artifacts are stable.
- Every version needs its own immutable manifest folder in `microsoft/winget-pkgs`, for example `manifests/f/Finesssee/Win-CodexBar/0.23.6/`. Winget doesn't track "latest".
- For a routine bump, copy the previous approved folder and change only `PackageVersion`, `InstallerUrl`, `InstallerSha256`, `DisplayName`, `DisplayVersion`, `ReleaseNotes` and `ReleaseNotesUrl`.
- Keep `PackageIdentifier`, `InstallerType`, `Scope`, `ProductCode`, `Publisher`, the package URLs and the silent install behavior unchanged unless there is a real packaging reason.
- Before you open a Winget PR, check that the installer URL resolves and recompute the SHA-256 from the downloaded file. On Windows, run `winget validate` when it is available.
- The first submission was approved in `microsoft/winget-pkgs#366653` and the v0.23.5 update in `microsoft/winget-pkgs#366794`. Later updates still go through Microsoft validation and review.
