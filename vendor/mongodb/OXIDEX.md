# Oxidex changes

This directory contains the Apache-2.0 MongoDB Rust driver 3.11.0 source published on crates.io. The package records upstream revision `ea756de533cd682fc8b47d56ae8e11707c0a861f` and source directory `driver`.

The Oxidex patch adds an in-memory DER trust anchor for the Rustls transport and an opt-in, shared one-time SCRAM-SHA-256 credential. Connection establishment rejects an already-spent credential. The SCRAM implementation computes salted material per handshake, zeroizes that buffer at the end of the handshake, and has no global credential cache.
