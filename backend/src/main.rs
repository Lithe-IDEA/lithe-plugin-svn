//! The Subversion Support backend: a Lithe VCS provider for `svn`, spoken
//! over the plugin SDK's stdio transport.

// Handlers return the SDK's `FunctionError`, whose plugin variant is large.
#![allow(clippy::result_large_err)]

mod provider;
mod svn_output;
mod xml;

use lithe_plugin_sdk::Backend;

fn main() {
    let mut backend = Backend::new("svn-support").version(env!("CARGO_PKG_VERSION"));
    if let Err(error) = backend.vcs(provider::provider()) {
        eprintln!("{error}");
        std::process::exit(1);
    }
    std::process::exit(backend.listen());
}
