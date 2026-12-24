# Supplemental distribution notices

The Windows packaging hook uses these texts for locked packages whose Cargo archives omit the applicable upstream terms. The other notices come from the package archives. Update the supplemental sources when the corresponding lockfile versions change.

- `MPL-2.0.txt` applies to `selectors` 0.41.0. The corresponding source is available in the [crate archive](https://crates.io/crates/selectors/0.41.0) and [upstream revision](https://github.com/servo/stylo/tree/34d25f741765a0bdb894f8271852e633299352d8/selectors). [Mozilla license text](https://www.mozilla.org/MPL/2.0/)
- `webview2-rs-MIT.txt` applies to the locked `webview2-com`, `webview2-com-sys` and `webview2-com-macros` packages. [Upstream license](https://github.com/wravery/webview2-rs/blob/edc2caf886175ccaebe86078c9cfe1ae2a187328/LICENSE)
- `WebView2-SDK-LICENSE.txt` and `WebView2-SDK-NOTICE.txt` come from the Microsoft SDK version specified by the locked bindings for the native loader. [WebView2 SDK 1.0.3800.47](https://www.nuget.org/packages/Microsoft.Web.WebView2/1.0.3800.47)
- [keyed-priority-queue-MIT.txt](keyed-priority-queue-MIT.txt) applies to keyed_priority_queue 0.4.2. The Cargo archive omits the license held at the root of the [published source revision](https://github.com/AngelicosPhosphoros/keyed_priority_queue/blob/2656a970a1ff174010bb8ebfb676f922d2d59599/LICENSE.md).
- The Apache-2.0 text in [vendor/mongodb/LICENSE](../vendor/mongodb/LICENSE) also applies to `mongodb-internal-macros` 3.11.0. The Cargo archive omits the license from the same upstream MongoDB driver revision.
