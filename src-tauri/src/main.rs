// Prevents an additional console window on Windows in release.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    // `cernux mcp`: the MCP server an AI assistant (Claude Code, Cursor...) starts (no window, D43).
    if std::env::args_os().nth(1).is_some_and(|a| a == "mcp") {
        std::process::exit(cernux_lib::mcp_main());
    }
    cernux_lib::run()
}
