use clap::Parser;

/// A small service for the example plugins to test: CSV over HTTP, quotes over a WebSocket.
#[derive(Parser)]
struct Args {
    /// The port to listen on.
    #[arg(long, default_value_t = 8080)]
    port: u16,
    /// Break the contract: drop the CSV price column and the quote price.
    #[arg(long)]
    broken: bool,
}

#[tokio::main]
async fn main() -> std::io::Result<()> {
    let args = Args::parse();
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", args.port)).await?;
    let mode = if args.broken { " (broken)" } else { "" };
    println!(
        "demo-server{mode} listening on http://127.0.0.1:{} and ws://127.0.0.1:{}/quotes",
        args.port, args.port
    );
    axum::serve(listener, demo_server::app(args.broken)).await
}
