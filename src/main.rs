use clap::Parser;

fn main() {
    let cli = shed::Cli::parse();
    match shed::run(cli) {
        Ok(code) => std::process::exit(code),
        Err(err) => {
            eprintln!("error: {err:#}");
            std::process::exit(1);
        }
    }
}
