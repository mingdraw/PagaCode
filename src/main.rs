mod config;
mod files;
mod index;
mod lsp;
mod patch;
mod process;
mod protocol;
mod report;
mod symbols;
mod vcs;

fn main() -> std::process::ExitCode {
    match protocol::main_cli() {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(code) => {
            eprintln!("PagaCode: {code}");
            std::process::ExitCode::FAILURE
        }
    }
}
