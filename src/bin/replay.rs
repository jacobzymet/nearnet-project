//! Entry point for the replay command-line binary.
fn main() -> std::io::Result<()> {
    nearnet::replay::cli_main()
}
