//! mdrs: command line surface for the mdrs editor.
//!
//!   mdrs serve [file]        start the local editor (browser UI, Rust engine)
//!   mdrs render <file>       markdown to standalone HTML
//!   mdrs stats <file>        word / character statistics
//!   mdrs --version

use std::path::PathBuf;
use std::process::ExitCode;

use mdcore::{export, stats, Doc, Engine};
use mdrs::server;

fn usage() -> &'static str {
    "mdrs - a WYSIWYG markdown editor with a Rust core

USAGE:
    mdrs [FILE]                        start the editor (double-click or drag a .md file onto the exe)
    mdrs serve [FILE] [--port N] [--no-open]
    mdrs render FILE [--out HTML] [--fragment]
    mdrs stats FILE
    mdrs outline FILE
    mdrs section FILE HEADING [--replace TEXT]
    mdrs --version
    mdrs check-update                  print the GitHub release check as JSON
"
}

fn run_serve(args: &[String]) -> ExitCode {
    let mut file: Option<PathBuf> = None;
    let mut port = 7801u16;
    let mut open = true;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--port" => {
                i += 1;
                match args.get(i).and_then(|v| v.parse::<u16>().ok()) {
                    Some(p) => port = p,
                    None => {
                        eprintln!("mdrs: --port needs a number");
                        return ExitCode::FAILURE;
                    }
                }
            }
            "--no-open" => open = false,
            other => file = Some(PathBuf::from(other)),
        }
        i += 1;
    }
    let engine = match &file {
        Some(p) => match Engine::open(p) {
            Ok(e) => e,
            Err(err) => {
                eprintln!("mdrs: cannot open {}: {}", p.display(), err);
                Engine::new("")
            }
        },
        // First launch: open the welcome note on disk instead of an unnamed
        // buffer, so the sidebar and autosave point at a real file from the
        // start (the note is created once and then treated like any other).
        None => mdrs::default_engine(),
    };
    match server::serve(engine, port, open) {
        Ok(url) => {
            println!("mdrs listening on {}", url);
            println!("press Ctrl+C to stop");
            loop {
                std::thread::sleep(std::time::Duration::from_secs(3600));
            }
        }
        Err(e) => {
            eprintln!("mdrs: server failed: {}", e);
            ExitCode::FAILURE
        }
    }
}

#[cfg(windows)]
extern "system" {
    fn GetConsoleWindow() -> *mut std::ffi::c_void;
    fn ShowWindow(hwnd: *mut std::ffi::c_void, cmd_show: i32) -> i32;
}

#[cfg(windows)]
fn hide_console_window() {
    unsafe {
        let hwnd = GetConsoleWindow();
        if !hwnd.is_null() {
            ShowWindow(hwnd, 0); // SW_HIDE
        }
    }
}

#[cfg(not(windows))]
fn hide_console_window() {}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.is_empty() {
        hide_console_window();
        return run_serve(&[]);
    }
    if args[0] == "-h" || args[0] == "--help" {
        print!("{}", usage());
        return ExitCode::SUCCESS;
    }
    match args[0].as_str() {
        "--version" | "-V" => {
            println!("dianmo {} (mdrs)", mdrs::version::VERSION);
            ExitCode::SUCCESS
        }
        "check-update" => {
            println!("{}", mdrs::update::check());
            ExitCode::SUCCESS
        }
        "serve" => run_serve(&args[1..]),
        "render" => {
            let mut file: Option<PathBuf> = None;
            let mut out: Option<PathBuf> = None;
            let mut fragment = false;
            let mut i = 1;
            while i < args.len() {
                match args[i].as_str() {
                    "--out" | "-o" => {
                        i += 1;
                        out = args.get(i).map(PathBuf::from);
                    }
                    "--fragment" => fragment = true,
                    other => file = Some(PathBuf::from(other)),
                }
                i += 1;
            }
            let Some(file) = file else {
                eprintln!("mdrs render: missing FILE");
                return ExitCode::FAILURE;
            };
            let text = match std::fs::read_to_string(&file) {
                Ok(t) => t,
                Err(e) => {
                    eprintln!("mdrs render: {}: {}", file.display(), e);
                    return ExitCode::FAILURE;
                }
            };
            let opts = export::ExportOptions { standalone: !fragment, ..Default::default() };
            let html = export::to_html(&text, &opts);
            match out {
                Some(p) => {
                    if let Err(e) = std::fs::write(&p, &html) {
                        eprintln!("mdrs render: write {}: {}", p.display(), e);
                        return ExitCode::FAILURE;
                    }
                    println!("wrote {}", p.display());
                }
                None => println!("{}", html),
            }
            ExitCode::SUCCESS
        }
        "stats" => {
            let Some(file) = args.get(1) else {
                eprintln!("mdrs stats: missing FILE");
                return ExitCode::FAILURE;
            };
            let text = match std::fs::read_to_string(file) {
                Ok(t) => t,
                Err(e) => {
                    eprintln!("mdrs stats: {}: {}", file, e);
                    return ExitCode::FAILURE;
                }
            };
            let s = stats::compute(&Doc::new(&text));
            println!("words:   {}", s.words);
            println!("chars:   {}", s.chars);
            println!("cjk:     {}", s.cjk);
            println!("lines:   {}", s.lines);
            println!("minutes: {}", s.minutes);
            ExitCode::SUCCESS
        }
        "outline" => {
            let Some(file) = args.get(1) else {
                eprintln!("mdrs outline: missing FILE");
                return ExitCode::FAILURE;
            };
            let text = match std::fs::read_to_string(file) {
                Ok(t) => t,
                Err(e) => {
                    eprintln!("mdrs outline: {}: {}", file, e);
                    return ExitCode::FAILURE;
                }
            };
            let doc = Doc::new(&text);
            let lines = doc.lines();
            let blocks = mdcore::block::parse_blocks(&lines);
            for h in mdcore::outline::build(&blocks, &lines) {
                println!("{}\tH{}\t{}", h.line + 1, h.level, h.text);
            }
            ExitCode::SUCCESS
        }
        "section" => {
            let Some(file) = args.get(1) else {
                eprintln!("mdrs section: missing FILE");
                return ExitCode::FAILURE;
            };
            let Some(heading_query) = args.get(2) else {
                eprintln!("mdrs section: missing HEADING");
                return ExitCode::FAILURE;
            };
            let mut replacement: Option<String> = None;
            let mut i = 3;
            while i < args.len() {
                if args[i] == "--replace" {
                    i += 1;
                    replacement = args.get(i).cloned();
                }
                i += 1;
            }
            let text = match std::fs::read_to_string(file) {
                Ok(t) => t,
                Err(e) => {
                    eprintln!("mdrs section: {}: {}", file, e);
                    return ExitCode::FAILURE;
                }
            };
            let doc = Doc::new(&text);
            let lines = doc.lines();
            let blocks = mdcore::block::parse_blocks(&lines);
            let headings = mdcore::outline::build(&blocks, &lines);
            let needle = heading_query.to_lowercase();
            let Some(idx) = headings.iter().position(|h| h.text.to_lowercase().contains(&needle)) else {
                eprintln!("mdrs section: heading '{}' not found", heading_query);
                return ExitCode::FAILURE;
            };
            let start_line = headings[idx].line;
            let level = headings[idx].level;
            let end_line = headings[idx + 1..]
                .iter()
                .find(|h| h.level <= level)
                .map(|h| h.line)
                .unwrap_or(lines.len());
            if let Some(rep) = replacement {
                let mut out_lines: Vec<String> = lines.iter().map(|s| s.to_string()).collect();
                let rep_lines: Vec<String> = rep.split('\n').map(|s| s.to_string()).collect();
                out_lines.splice(start_line..end_line, rep_lines);
                let mut new_doc = Doc::new(&text);
                new_doc.replace(&out_lines.join("\n"));
                if let Err(e) = std::fs::write(file, new_doc.to_disk_string()) {
                    eprintln!("mdrs section: write {}: {}", file, e);
                    return ExitCode::FAILURE;
                }
                println!("updated section '{}' (lines {}..{})", headings[idx].text, start_line + 1, end_line);
            } else {
                println!("{}", lines[start_line..end_line].join("\n"));
            }
            ExitCode::SUCCESS
        }
        other => {
            if !other.starts_with('-') && (PathBuf::from(other).exists() || other.ends_with(".md") || other.ends_with(".markdown") || other.ends_with(".txt")) {
                return run_serve(&args);
            }
            eprintln!("mdrs: unknown command '{}'\n\n{}", other, usage());
            ExitCode::FAILURE
        }
    }
}
