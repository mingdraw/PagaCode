mod config;
mod files;
mod graph;
mod index;
mod lsp;
mod patch;
mod process;
mod protocol;
mod report;
mod symbols;
mod update;
mod vcs;
mod windows_ssh;

fn main() -> std::process::ExitCode {
    match protocol::main_cli() {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(code) => {
            eprintln!("PagaCode: {code}");
            windows_ssh::exit_code(code)
        }
    }
}
