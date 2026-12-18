//! External module crates (Rust plugins) linked at image build time; each
//! registers itself like a module. `scripts/add-plugins.sh` appends one
//! `use … as _;` line per plugin below.
