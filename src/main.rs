use clap::{Parser, Subcommand};

#[derive(Debug, Parser)]
#[command(
    name = "godot-runtime-mcp",
    version,
    about = "Zero-focus-steal Godot 4 runtime automation MCP server and CLI"
)]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}

#[derive(Debug, Subcommand)]
enum Commands {
    /// Discover Godot, probe display backends, and write default config.toml
    Init,
    /// Install or remove MCP server entries across supported coding agents
    Setup,
    /// Inspect Godot executable, virtual display backends, and Vulkan/OpenGL readiness
    Doctor,
    /// Run the embedded smoke probe across backend/renderer combinations
    Probe,
    /// Start the MCP server over stdio
    Serve,
}

#[tokio::main]
async fn main() {
    let cli = Cli::parse();
    match cli.command {
        Commands::Init => eprintln!("godot-runtime-mcp init: not yet wired (Task 7)"),
        Commands::Setup => eprintln!("godot-runtime-mcp setup: not yet wired (Task 7)"),
        Commands::Doctor => eprintln!("godot-runtime-mcp doctor: not yet wired (Task 7)"),
        Commands::Probe => eprintln!("godot-runtime-mcp probe: not yet wired (Task 7)"),
        Commands::Serve => eprintln!("godot-runtime-mcp serve: not yet wired (Task 6)"),
    }
}
