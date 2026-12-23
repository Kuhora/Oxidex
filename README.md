# Oxidex

Oxidex is a free, open-source, local-first desktop project for managing databases from one application.

Oxidex supports PostgreSQL and MySQL 8.4 on Windows. Both use verified TLS, native connection profiles, streamed SQL results, transaction controls, and a Database Explorer. MySQL executes one statement per request and provides a metadata explorer. PostgreSQL also supports scripts, visual record editing, schema design, and CSV import and export.

Download the Windows x64 installer from [GitHub Releases](https://github.com/Kuhora/Oxidex/releases). Setup installs for the current user and uses the WebView2 Evergreen Runtime. If the runtime is missing, setup requires internet access to obtain it. The unsigned installer may produce a Windows SmartScreen warning. See the [build and packaging instructions](docs/development.md#sprint-04-integrated-validation-and-windows-packaging) and the [validation record](docs/sprint-04-task-4.6-review.md).

Enter `user@host:port/database` and the password separately in the Windows prompt. Public trust anchors are the default. For a private issuer, enter `ca:user@host:port/database` and select its DER certificate. The selection applies only to this run. Cancelling the picker opens the workspace without database access.

- [Product requirements](docs/requirements.md)
- [Architecture](docs/architecture.md)
- [Development setup](docs/development.md)
- [Quality standards](docs/quality.md)
- [Roadmap](docs/roadmap.md)
- [MIT License](LICENSE)
