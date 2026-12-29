//! Entry point for the peer command-line binary.
fn main() -> std::io::Result<()> {
    nearnet::fed::peer_cli_main()
}
