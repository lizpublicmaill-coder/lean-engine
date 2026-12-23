//! Command line front-end for the engine (development harness).
//!
//!   lean-engine fetch  <url> [--max-bytes N]
//!   lean-engine dom    <url|file> [--text]
//!   lean-engine render <url|file> --out out.png [--width N] [--height N] [--scroll N]
//!   lean-engine view   <url|file> [--width N] [--height N]      (Windows, native window)
//!   lean-engine version

use std::path::Path;
use std::process::ExitCode;

use url::Url;

use lean_engine::dom::Document;
use lean_engine::{net, render_file, render_url, RenderOptions};

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.is_empty() {
        print_usage();
        return ExitCode::SUCCESS;
    }
    let cmd = args[0].as_str();
    let rest = &args[1..];
    let result = match cmd {
        "version" | "--version" | "-V" => {
            println!("lean-engine {}", env!("CARGO_PKG_VERSION"));
            Ok(())
        }
        "help" | "--help" | "-h" => {
            print_usage();
            Ok(())
        }
        "fetch" => cmd_fetch(rest),
        "dom" => cmd_dom(rest),
        "render" => cmd_render(rest),
        "view" => cmd_view(rest),
        other => Err(format!("unknown command: {other}")),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("error: {err}");
            ExitCode::FAILURE
        }
    }
}

fn print_usage() {
    println!(
        "lean-engine {} - lightweight browser engine\n\n\
         USAGE:\n  \
           lean-engine fetch  <url> [--max-bytes N]\n  \
           lean-engine dom    <url|file> [--text]\n  \
           lean-engine render <url|file> --out out.png [--width N] [--height N] [--scroll N]\n  \
           lean-engine view   <url|file> [--width N] [--height N]\n  \
           lean-engine version",
        env!("CARGO_PKG_VERSION")
    );
}

/// Value following a `--flag` argument.
fn flag_value(args: &[String], name: &str) -> Option<String> {
    args.iter().position(|a| a == name).and_then(|i| args.get(i + 1).cloned())
}

fn has_flag(args: &[String], name: &str) -> bool {
    args.iter().any(|a| a == name)
}

/// Positional arguments (every `--flag` consumes the following argument).
fn positional(args: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < args.len() {
        if args[i].starts_with("--") {
            i += 2;
        } else {
            out.push(args[i].clone());
            i += 1;
        }
    }
    out
}

fn parse_target(text: &str) -> Result<Url, String> {
    let text = text.trim();
    if text.starts_with("http://") || text.starts_with("https://") || text.starts_with("file://") {
        Url::parse(text).map_err(|e| format!("invalid url {text}: {e}"))
    } else {
        Url::parse(&format!("https://{text}")).map_err(|e| format!("invalid url {text}: {e}"))
    }
}

fn cmd_fetch(args: &[String]) -> Result<(), String> {
    let pos = positional(args);
    let target = pos.first().ok_or_else(|| "fetch: missing <url>".to_string())?;
    let max_bytes = flag_value(args, "--max-bytes")
        .and_then(|v| v.parse::<usize>().ok())
        .unwrap_or(4 * 1024 * 1024);
    let url = parse_target(target)?;
    let result = net::fetch(&url, max_bytes)?;
    println!("status:       {}", result.status);
    println!("final url:    {}", result.final_url);
    println!("content-type: {}", result.content_type.unwrap_or_else(|| "(none)".to_string()));
    println!("bytes:        {}{}", result.body.len(), if result.truncated { " (truncated)" } else { "" });
    Ok(())
}

fn cmd_dom(args: &[String]) -> Result<(), String> {
    let pos = positional(args);
    let target = pos.first().ok_or_else(|| "dom: missing <url|file>".to_string())?;
    let (source, url) = if target.starts_with("http://") || target.starts_with("https://") {
        let url = Url::parse(target).map_err(|e| format!("invalid url {target}: {e}"))?;
        let fetched = net::fetch(&url, 16 * 1024 * 1024)?;
        (String::from_utf8_lossy(&fetched.body).to_string(), Some(fetched.final_url))
    } else {
        let abs = Path::new(target)
            .canonicalize()
            .map_err(|e| format!("cannot resolve {target}: {e}"))?;
        let source = std::fs::read(&abs).map_err(|e| format!("cannot read {}: {e}", abs.display()))?;
        (String::from_utf8_lossy(&source).to_string(), Url::from_file_path(&abs).ok())
    };
    let doc = Document::parse_html(&source, url);
    let text = doc.text_content();
    println!("title:     {}", doc.title());
    println!("elements:  {}", doc.element_count());
    println!("text len:  {}", text.chars().count());
    if has_flag(args, "--text") {
        println!("--- text ---");
        println!("{text}");
    }
    Ok(())
}

fn cmd_render(args: &[String]) -> Result<(), String> {
    let pos = positional(args);
    let target = pos.first().ok_or_else(|| "render: missing <url|file>".to_string())?;
    let out = flag_value(args, "--out").ok_or_else(|| "render: missing --out <file.png>".to_string())?;
    let width = flag_value(args, "--width").and_then(|v| v.parse::<u32>().ok()).unwrap_or(1280);
    let height = flag_value(args, "--height").and_then(|v| v.parse::<u32>().ok()).unwrap_or(800);
    let scroll = flag_value(args, "--scroll").and_then(|v| v.parse::<f32>().ok()).unwrap_or(0.0);
    let opts = RenderOptions { width, height, scroll_y: scroll };

    let rendered = if target.starts_with("http://") || target.starts_with("https://") || target.starts_with("file://") {
        render_url(target, &opts)?
    } else {
        render_file(Path::new(target), &opts)?
    };

    let out_path = Path::new(&out);
    if let Some(parent) = out_path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent).map_err(|e| format!("cannot create {}: {e}", parent.display()))?;
        }
    }
    std::fs::write(out_path, &rendered.png).map_err(|e| format!("cannot write {out}: {e}"))?;

    println!("rendered:  {target}");
    println!("final url: {}", rendered.final_url);
    println!("title:     {}", rendered.title);
    println!("viewport:  {width}x{height}  document height: {:.0}", rendered.document_height);
    println!("items:     {} ({} images drawn)", rendered.display_items, rendered.images_rendered);
    println!("links:     {}", rendered.links.len());
    println!("fonts:     {}", if rendered.fonts_loaded { "loaded" } else { "not found (text measured with fallbacks)" });
    println!("png:       {out} ({} bytes)", rendered.png.len());
    Ok(())
}

fn cmd_view(args: &[String]) -> Result<(), String> {
    let pos = positional(args);
    let target = pos.first().ok_or_else(|| "view: missing <url|file>".to_string())?;
    let width = flag_value(args, "--width").and_then(|v| v.parse::<u32>().ok()).unwrap_or(1000);
    let height = flag_value(args, "--height").and_then(|v| v.parse::<u32>().ok()).unwrap_or(760);
    let normalized = if target.starts_with("http://")
        || target.starts_with("https://")
        || target.starts_with("file://")
        || Path::new(target).exists()
    {
        target.clone()
    } else {
        format!("https://{target}")
    };
    lean_engine::viewer::run(&normalized, width, height)
}
