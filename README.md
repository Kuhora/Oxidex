# Oxidex

Oxidex is a free, open-source, local-first desktop project for managing databases from one application.

The Windows v0.2 workspace supports temporary PostgreSQL editor sessions, Statement and Script execution, SQL selection, bound parameters, explicit transactions, streamed results and a Database Explorer with [CSV import and export](docs/sprint-08.md). It connects directly over verified TLS. Connection credentials stay in memory for the authorized run.

Download the Windows x64 installer from [GitHub Releases](https://github.com/Kuhora/Oxidex/releases). Setup installs for the current user and uses the WebView2 Evergreen Runtime. If the runtime is missing, setup requires internet access to obtain it. The unsigned installer may produce a Windows SmartScreen warning. See the [build and packaging instructions](docs/development.md#sprint-04-integrated-validation-and-windows-packaging) and the [validation record](docs/sprint-04-task-4.6-review.md).

Enter `user@host:port/database` and the password separately in the Windows prompt. Public trust anchors are the default. For a private issuer, enter `ca:user@host:port/database` and select its DER certificate. The selection applies only to this run. Cancelling the picker opens the workspace without database access.

- [Product requirements](docs/requirements.md)
- [Architecture](docs/architecture.md)
- [Development setup](docs/development.md)
- [Quality standards](docs/quality.md)
- [Roadmap](docs/roadmap.md)
- [MIT License](LICENSE)
