use kkori_analysis::AnalysisLimits;
use kkori_server::{
    api,
    ingest::{sync_once, BlockFinality, HttpRpc, IngestBatch},
    model::{JobTransition, JobsQuery, Scope},
    store::Store,
    worker::{analyze_and_enqueue, analyze_from_store, StoredWorkerInput, WorkerInput},
};
use serde::Deserialize;
use serde_json::json;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct SyncInput {
    scope: Scope,
    start_block: u64,
    max_blocks: u64,
    reorg_depth: u64,
    finality: BlockFinality,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct SeedInput {
    scope: Scope,
    block: u64,
    finality: BlockFinality,
}

async fn read<T: serde::de::DeserializeOwned>(
    path: Option<&String>,
) -> Result<T, Box<dyn std::error::Error>> {
    let path = path.ok_or("a JSON input file is required")?;
    let meta = tokio::fs::metadata(path).await?;
    if meta.len() > 16_000_000 {
        return Err("input exceeds 16 MB".into());
    }
    Ok(serde_json::from_slice(&tokio::fs::read(path).await?)?)
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let command = args.first().map(String::as_str).unwrap_or("help");
    if command == "help" {
        println!("kkori-server migrate | serve | register-scope FILE | ingest FILE | sync-once FILE | fetch-seed FILE | analyze FILE | analyze-stored FILE | transition FILE | job ID | jobs FILE\nSet KKORI_DATABASE_URL; sync-once/fetch-seed also use GIWA_RPC_HTTP_URL. Public HTTP only exposes GET routes.");
        return Ok(());
    }
    if command == "fetch-seed" {
        let input: SeedInput = read(args.get(1)).await?;
        let rpc = HttpRpc::new(
            std::env::var("GIWA_RPC_HTTP_URL").map_err(|_| "GIWA_RPC_HTTP_URL is required")?,
        )?;
        println!(
            "{}",
            serde_json::to_string(
                &kkori_server::history::fetch_seed(&rpc, &input.scope, input.block, input.finality)
                    .await?
            )?
        );
        return Ok(());
    }
    let db_url =
        std::env::var("KKORI_DATABASE_URL").map_err(|_| "KKORI_DATABASE_URL is required")?;
    let store = Store::connect(&db_url).await?;
    match command {
        "migrate" => {
            store.migrate().await?;
            println!("schema ready");
        }
        "serve" => {
            let address = std::env::var("KKORI_BIND").unwrap_or_else(|_| "127.0.0.1:4180".into());
            let origin = std::env::var("KKORI_ALLOWED_ORIGIN")
                .ok()
                .map(|v| v.parse())
                .transpose()?;
            let listener = tokio::net::TcpListener::bind(&address).await?;
            axum::serve(listener, api::router(store, origin))
                .with_graceful_shutdown(async {
                    let _ = tokio::signal::ctrl_c().await;
                })
                .await?;
        }
        "register-scope" => {
            let input: Scope = read(args.get(1)).await?;
            println!("{}", store.register_scope(&input).await?);
        }
        "ingest" => {
            let input: IngestBatch = read(args.get(1)).await?;
            store.ingest(&input).await?;
            println!(
                "{}",
                json!({"blocks":input.blocks.len(),"logs":input.logs.len()})
            );
        }
        "sync-once" => {
            let input: SyncInput = read(args.get(1)).await?;
            let rpc = HttpRpc::new(
                std::env::var("GIWA_RPC_HTTP_URL").map_err(|_| "GIWA_RPC_HTTP_URL is required")?,
            )?;
            store.register_scope(&input.scope).await?;
            let result = sync_once(
                &store,
                &rpc,
                &input.scope,
                input.start_block,
                input.max_blocks,
                input.reorg_depth,
                input.finality,
            )
            .await?;
            println!(
                "{}",
                json!({"blocks":result.as_ref().map_or(0,|b|b.blocks.len()),"logs":result.as_ref().map_or(0,|b|b.logs.len())})
            );
        }
        "analyze" => {
            let input: WorkerInput = read(args.get(1)).await?;
            println!(
                "{}",
                serde_json::to_string(
                    &analyze_and_enqueue(&store, &input, AnalysisLimits::default()).await?
                )?
            );
        }
        "analyze-stored" => {
            let input: StoredWorkerInput = read(args.get(1)).await?;
            println!(
                "{}",
                serde_json::to_string(
                    &analyze_from_store(&store, &input, AnalysisLimits::default()).await?
                )?
            );
        }
        "transition" => {
            let input: JobTransition = read(args.get(1)).await?;
            store.transition(&input).await?;
            println!("{}", json!({"status":input.next}));
        }
        "jobs" => {
            let input: JobsQuery = read(args.get(1)).await?;
            println!("{}", store.jobs(&input).await?);
        }
        "job" => {
            println!(
                "{}",
                store.job(args.get(1).ok_or("job ID required")?).await?
            );
        }
        _ => return Err("unknown command; use help".into()),
    }
    Ok(())
}
