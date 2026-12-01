//! Lightweight authoritative world server and line-delimited JSON protocol.
//!
//! Run with `palmbeachcraft --server` or the dedicated `pbc-server` binary.
//! Clients request chunks and submit player actions; the server owns generation,
//! validation, and persistence of the world state.

use crate::{
    modding::ModManager,
    save_load::{self, WorldMetadata},
    world::{Block, ChunkData, VoxelWorld, D, H, W},
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    env, fs,
    io::{BufRead, BufReader, Read, Write},
    net::{SocketAddr, TcpListener, TcpStream},
    path::Path,
    sync::{Arc, Mutex},
    thread,
    time::Duration,
};

pub const DEFAULT_PORT: u16 = 21_370;
const PROTOCOL_VERSION: u32 = 1;
const MAX_REQUEST_BYTES: usize = 64 * 1024;

#[derive(Clone, Debug)]
pub struct ServerInfo {
    pub world_id: String,
    pub seed: u64,
    pub creative: bool,
}

/// Verify a host and retrieve the world identity used by the multiplayer menu.
pub fn query_server(address: &str) -> Result<ServerInfo, String> {
    let mut stream = connect_to(address)?;
    writeln!(stream, "{{\"op\":\"ping\"}}").map_err(|e| e.to_string())?;
    let response = read_response(stream)?;
    if response.get("ok").and_then(Value::as_bool) != Some(true)
        || response.get("protocol").and_then(Value::as_u64) != Some(PROTOCOL_VERSION as u64)
    {
        return Err(response
            .get("error")
            .and_then(Value::as_str)
            .unwrap_or("server protocol mismatch")
            .to_string());
    }
    let world_id = response
        .get("world")
        .and_then(Value::as_str)
        .ok_or_else(|| "server response is missing its world id".to_string())?;
    let seed = response
        .get("seed")
        .and_then(Value::as_u64)
        .ok_or_else(|| "server response is missing its world seed".to_string())?;
    let creative = response
        .get("creative")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    Ok(ServerInfo {
        world_id: world_id.to_string(),
        seed,
        creative,
    })
}

/// Request a chunk snapshot. Chunk generation and saved edits remain owned by
/// the server; the client only reconstructs the block and light buffers.
pub fn send_block_updates(address: &str, updates: &[(i32, i32, i32, u16)]) -> Result<(), String> {
    if updates.is_empty() {
        return Ok(());
    }
    let mut stream = connect_to(address)?;
    let mut reader = BufReader::new(stream.try_clone().map_err(|e| e.to_string())?);
    for &(x, y, z, block) in updates {
        writeln!(stream, "{{\"op\":\"set_block\",\"x\":{x},\"y\":{y},\"z\":{z},\"block\":{block}}}")
            .map_err(|e| e.to_string())?;
        stream.flush().map_err(|e| e.to_string())?;
        let mut response = String::new();
        reader
            .read_line(&mut response)
            .map_err(|e| format!("reading block-edit response failed: {e}"))?;
        let value: Value = serde_json::from_str(&response)
            .map_err(|e| format!("server sent invalid block-edit response: {e}"))?;
        if value.get("ok").and_then(Value::as_bool) != Some(true) {
            return Err(value
                .get("error")
                .and_then(Value::as_str)
                .unwrap_or("server rejected block edit")
                .to_string());
        }
    }
    Ok(())
}

pub fn fetch_chunk(address: &str, cx: i32, cz: i32) -> Result<ChunkData, String> {
    let mut stream = connect_to(address)?;
    writeln!(stream, "{{\"op\":\"get_chunk\",\"cx\":{cx},\"cz\":{cz}}}")
        .map_err(|e| e.to_string())?;
    let response = read_response(stream)?;
    if response.get("ok").and_then(Value::as_bool) != Some(true)
        || response.get("protocol").and_then(Value::as_u64) != Some(PROTOCOL_VERSION as u64)
    {
        return Err(response
            .get("error")
            .and_then(Value::as_str)
            .unwrap_or("server protocol mismatch")
            .to_string());
    }
    if response.get("width").and_then(Value::as_u64) != Some(W as u64)
        || response.get("height").and_then(Value::as_u64) != Some(H as u64)
        || response.get("depth").and_then(Value::as_u64) != Some(D as u64)
    {
        return Err("server chunk dimensions are incompatible with this client".into());
    }
    let blocks = response
        .get("blocks")
        .and_then(Value::as_array)
        .ok_or_else(|| "server response is missing chunk data".to_string())?;
    if blocks.len() != W * H * D {
        return Err("server sent a chunk with an invalid block count".into());
    }
    let block_ids = blocks
        .iter()
        .map(|value| {
            value
                .as_u64()
                .and_then(|id| u16::try_from(id).ok())
                .map(Block)
                .ok_or_else(|| "server sent an invalid block id".to_string())
        })
        .collect::<Result<Vec<_>, _>>()?;
    let mut chunk = ChunkData::new(cx, cz);
    chunk.blocks = block_ids;
    crate::lighting::compute_chunk_light(&mut chunk);
    Ok(chunk)
}

fn connect_to(address: &str) -> Result<TcpStream, String> {
    let address: SocketAddr = address
        .trim()
        .parse()
        .map_err(|e| format!("Use an IP address and port, for example 127.0.0.1:{DEFAULT_PORT}: {e}"))?;
    let mut stream = TcpStream::connect_timeout(&address, Duration::from_secs(3))
        .map_err(|e| format!("could not connect to {address}: {e}"))?;
    stream
        .set_read_timeout(Some(Duration::from_secs(8)))
        .map_err(|e| e.to_string())?;
    stream
        .set_write_timeout(Some(Duration::from_secs(3)))
        .map_err(|e| e.to_string())?;
    Ok(stream)
}

fn read_response(stream: TcpStream) -> Result<Value, String> {
    let mut response = String::new();
    BufReader::new(stream)
        .read_line(&mut response)
        .map_err(|e| format!("reading server response failed: {e}"))?;
    serde_json::from_str(&response).map_err(|e| format!("server sent invalid response: {e}"))
}

#[derive(Debug, Deserialize)]
struct Request {
    op: String,
    cx: Option<i32>,
    cz: Option<i32>,
    x: Option<i32>,
    y: Option<i32>,
    z: Option<i32>,
    block: Option<u16>,
}

#[derive(Serialize)]
struct ChunkResponse {
    ok: bool,
    protocol: u32,
    cx: i32,
    cz: i32,
    width: usize,
    height: usize,
    depth: usize,
    // Flat order matches ChunkData::idx: x + W * (z + D * y).
    blocks: Vec<u16>,
}

struct ServerState {
    world: VoxelWorld,
    meta: WorldMetadata,
}

type SharedState = Arc<Mutex<ServerState>>;

/// The server binary starts in server mode without flags; the main game binary
/// opts in with `--server` so ordinary game launches are unchanged.
pub fn should_start(args: &[String]) -> bool {
    args.iter().any(|arg| arg == "--server")
        || env::current_exe()
            .ok()
            .and_then(|path| path.file_stem().map(|s| s.to_string_lossy().to_ascii_lowercase()))
            .is_some_and(|stem| stem == "pbc-server" || stem == "pbc-server.exe")
}

pub fn run_from_args(args: &[String]) -> Result<(), String> {
    let mut bind = format!("127.0.0.1:{DEFAULT_PORT}");
    let mut world_id = "server-world".to_string();
    let mut seed = None;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--server" => {}
            "--bind" => bind = next_value(args, &mut i, "--bind")?,
            "--world" => world_id = next_value(args, &mut i, "--world")?,
            "--seed" => {
                let raw = next_value(args, &mut i, "--seed")?;
                seed = Some(raw.parse::<u64>().map_err(|_| format!("invalid seed: {raw}"))?);
            }
            "--help" | "-h" => {
                print_help();
                return Ok(());
            }
            other => return Err(format!("unknown server option: {other}\nUse --help for usage.")),
        }
        i += 1;
    }

    let world_id = validate_world_id(&world_id)?;
    let address: SocketAddr = bind
        .parse()
        .map_err(|e| format!("invalid bind address '{bind}': {e}"))?;
    let meta = load_or_create_world(&world_id, seed)?;
    let mods = ModManager::discover("mods");
    for issue in &mods.issues {
        eprintln!("mod loader: {issue}");
    }
    let state = ServerState {
        world: VoxelWorld::new(meta.seed, mods.blocks),
        meta,
    };
    let listener = TcpListener::bind(address)
        .map_err(|e| format!("could not listen on {address}: {e}"))?;
    println!(
        "PalmBeachCraft authoritative server listening on {} | world={} | seed={} | protocol={}",
        listener.local_addr().map_err(|e| e.to_string())?,
        state.meta.id,
        state.meta.seed,
        PROTOCOL_VERSION
    );
    println!("Press Ctrl+C to stop. World edits are saved as they happen.");

    let shared = Arc::new(Mutex::new(state));
    for incoming in listener.incoming() {
        match incoming {
            Ok(stream) => {
                let state = Arc::clone(&shared);
                thread::spawn(move || {
                    if let Err(error) = handle_connection(stream, state) {
                        eprintln!("client disconnected: {error}");
                    }
                });
            }
            Err(error) => eprintln!("accept failed: {error}"),
        }
    }
    Ok(())
}

fn next_value(args: &[String], index: &mut usize, option: &str) -> Result<String, String> {
    *index += 1;
    args.get(*index)
        .cloned()
        .ok_or_else(|| format!("{option} requires a value"))
}

pub fn validate_world_id(id: &str) -> Result<String, String> {
    if id.is_empty()
        || id.len() > 64
        || !id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
    {
        return Err("world id must be 1–64 ASCII letters, digits, '-' or '_' (no paths)".into());
    }
    Ok(id.to_ascii_lowercase())
}

fn load_or_create_world(id: &str, requested_seed: Option<u64>) -> Result<WorldMetadata, String> {
    let directory = save_load::world_dir(id);
    let path = directory.join("world.json");
    if path.is_file() {
        let content = fs::read_to_string(&path).map_err(|e| format!("read {}: {e}", path.display()))?;
        let meta: WorldMetadata = serde_json::from_str(&content)
            .map_err(|e| format!("parse {}: {e}", path.display()))?;
        if meta.id != id {
            return Err(format!("world metadata id mismatch in {}", path.display()));
        }
        if requested_seed.is_some_and(|seed| seed != meta.seed) {
            return Err(format!(
                "world '{id}' already exists with seed {}; refusing to replace it",
                meta.seed
            ));
        }
        return Ok(meta);
    }

    let seed = requested_seed.unwrap_or_else(random_seed);
    let mut meta = WorldMetadata::new(id.to_string(), seed, false);
    // WorldMetadata::new derives a slug from its name. The CLI id is already
    // validated and should remain the stable save-directory key.
    meta.id = id.to_string();
    save_load::save_world_meta(&meta)?;
    Ok(meta)
}

fn random_seed() -> u64 {
    use std::time::{SystemTime, UNIX_EPOCH};
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos() as u64)
        .unwrap_or(0x5042_4353_4552_5645)
}

fn handle_connection(mut stream: TcpStream, shared: SharedState) -> Result<(), String> {
    stream
        .set_nodelay(true)
        .map_err(|e| format!("set TCP_NODELAY: {e}"))?;
    let mut reader = BufReader::new(stream.try_clone().map_err(|e| e.to_string())?);
    loop {
        let mut line = Vec::new();
        let bytes = (&mut reader)
            .take((MAX_REQUEST_BYTES + 1) as u64)
            .read_until(b'\n', &mut line)
            .map_err(|e| format!("read request: {e}"))?;
        if bytes == 0 {
            return Ok(());
        }
        let response = if line.len() > MAX_REQUEST_BYTES {
            error("request too large")
        } else {
            match serde_json::from_slice::<Request>(&line) {
                Ok(request) => dispatch(request, &shared),
                Err(parse_error) => error(&format!("invalid JSON request: {parse_error}")),
            }
        };
        serde_json::to_writer(&mut stream, &response).map_err(|e| format!("write response: {e}"))?;
        stream.write_all(b"\n").map_err(|e| format!("write newline: {e}"))?;
        stream.flush().map_err(|e| format!("flush response: {e}"))?;
    }
}

fn dispatch(request: Request, shared: &SharedState) -> Value {
    match request.op.as_str() {
        "ping" => {
            let Ok(state) = shared.lock() else {
                return error("server state unavailable");
            };
            json!({
                "ok": true,
                "protocol": PROTOCOL_VERSION,
                "world": state.meta.id,
                "seed": state.meta.seed,
                "creative": state.meta.creative,
            })
        }
        "get_chunk" => {
            let (Some(cx), Some(cz)) = (request.cx, request.cz) else {
                return error("get_chunk requires cx and cz");
            };
            let Ok(mut state) = shared.lock() else {
                return error("server state unavailable");
            };
            match ensure_chunk(&mut state, cx, cz) {
                Ok(chunk) => serde_json::to_value(ChunkResponse {
                    ok: true,
                    protocol: PROTOCOL_VERSION,
                    cx,
                    cz,
                    width: W,
                    height: H,
                    depth: D,
                    blocks: chunk.blocks.iter().map(|block| block.0).collect(),
                })
                .unwrap_or_else(|e| error(&format!("serialize chunk: {e}"))),
                Err(e) => error(&e),
            }
        }
        "set_block" => {
            let (Some(x), Some(y), Some(z), Some(block_id)) =
                (request.x, request.y, request.z, request.block)
            else {
                return error("set_block requires x, y, z and block");
            };
            if y < 0 || y >= H as i32 {
                return error(&format!("y must be in 0..{}", H - 1));
            }
            if !is_known_block(block_id) {
                return error("unknown block id");
            }
            let cx = x.div_euclid(W as i32);
            let cz = z.div_euclid(D as i32);
            let Ok(mut state) = shared.lock() else {
                return error("server state unavailable");
            };
            if let Err(e) = ensure_chunk(&mut state, cx, cz) {
                return error(&e);
            }
            let key = (cx, cz);
            let lx = x.rem_euclid(W as i32) as usize;
            let lz = z.rem_euclid(D as i32) as usize;
            if let Some(chunk) = state.world.loaded.get_mut(&key) {
                chunk.set(lx, y as usize, lz, Block(block_id));
            } else {
                return error("chunk disappeared while applying edit");
            }
            let Some(edited) = state.world.loaded.get(&key) else {
                return error("edited chunk unavailable");
            };
            let original = state.world.generate_chunk(cx, cz);
            let path = save_load::chunk_delta_path(&state.meta.id, cx, cz);
            if let Err(e) = save_load::save_delta(path, &original, edited) {
                return error(&format!("could not persist block edit: {e}"));
            }
            json!({"ok": true, "protocol": PROTOCOL_VERSION, "x": x, "y": y, "z": z, "block": block_id})
        }
        _ => error("unknown operation; supported: ping, get_chunk, set_block"),
    }
}

fn ensure_chunk(state: &mut ServerState, cx: i32, cz: i32) -> Result<&ChunkData, String> {
    let key = (cx, cz);
    if !state.world.loaded.contains_key(&key) {
        let mut chunk = state.world.generate_chunk(cx, cz);
        let path = save_load::chunk_delta_path(&state.meta.id, cx, cz);
        if Path::new(&path).exists() {
            save_load::load_delta(path, &mut chunk)?;
        }
        state.world.loaded.insert(key, chunk);
    }
    state
        .world
        .loaded
        .get(&key)
        .ok_or_else(|| "chunk generation failed".to_string())
}

fn is_known_block(id: u16) -> bool {
    let block = Block(id);
    id <= 50 || block.is_fluid() || block.generated_info().is_some()
}

fn error(message: &str) -> Value {
    json!({"ok": false, "protocol": PROTOCOL_VERSION, "error": message})
}

#[cfg(test)]
mod tests {
    use super::validate_world_id;

    #[test]
    fn server_world_id_is_safe_and_normalized() {
        assert_eq!(validate_world_id("My-World_2").unwrap(), "my-world_2");
        assert!(validate_world_id("../outside").is_err());
        assert!(validate_world_id("").is_err());
        assert!(validate_world_id(&"x".repeat(65)).is_err());
    }
}

fn print_help() {
    println!(
        "PalmBeachCraft server\n\
         Usage: pbc-server [--bind 127.0.0.1:21370] [--world ID] [--seed N]\n\
         Or: palmbeachcraft --server [options]\n\
         Creates/loads saves/ID/world.json and serves newline-delimited JSON over TCP.\n\
         Protocol v1 operations: {{\"op\":\"ping\"}}, {{\"op\":\"get_chunk\",\"cx\":0,\"cz\":0}},\n\
         {{\"op\":\"set_block\",\"x\":0,\"y\":64,\"z\":0,\"block\":1}}.\n\
         Chunk generation, edits and saves are authoritative on the server."
    );
}
