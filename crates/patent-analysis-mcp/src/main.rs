mod contracts;
mod roots;
mod tools;
mod transport;

use std::io::{self, Write};
use std::process::ExitCode;

const HELP: &str = concat!(
    "usage: patent-analysis-mcp [-h] --input-root INPUT_ROOT\r\n",
    "                           --output-root OUTPUT_ROOT [--node NODE]\r\n",
    "\r\noptions:\r\n",
    "  -h, --help            show this help message and exit\r\n",
    "  --input-root INPUT_ROOT\r\n",
    "  --output-root OUTPUT_ROOT\r\n",
    "  --node NODE\r\n",
);

fn fail(code: u8, message: &[u8]) -> ExitCode {
    let _ = io::stderr().lock().write_all(message);
    ExitCode::from(code)
}

fn main() -> ExitCode {
    // Keep internal diagnostics and caller data off the MCP streams.
    std::panic::set_hook(Box::new(|_| {}));
    let arguments: Vec<_> = std::env::args_os().skip(1).collect();
    if arguments.len() == 1 && (arguments[0] == "--help" || arguments[0] == "-h") {
        return ExitCode::from(u8::from(
            io::stdout().lock().write_all(HELP.as_bytes()).is_err(),
        ));
    }
    let Ok(roots) = roots::Roots::parse(arguments) else {
        return fail(2, b"MCP startup configuration is invalid\r\n");
    };
    let tools = tools::Tools::new(roots);
    if transport::serve(io::stdin().lock(), io::stdout().lock(), tools).is_err() {
        return fail(1, b"MCP transport failed\r\n");
    }
    ExitCode::SUCCESS
}
