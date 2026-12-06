#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod api;
mod assets;
mod clustering;
mod datasets;
mod input_review;
mod jobs;
mod pipeline;
mod results;
mod scenario;
mod solvers;
mod state;
mod temporal;
mod util;

use std::path::PathBuf;
use std::sync::Arc;

use tao::dpi::LogicalSize;
use tao::event::{Event, WindowEvent};
use tao::event_loop::{ControlFlow, EventLoop};
use tao::window::WindowBuilder;
use wry::http::Response;
use wry::{WebContext, WebViewBuilder};

use api::Reply;
use state::AppState;

fn main() {
    let mut args = std::env::args_os().skip(1);
    if let Some(flag) = args.next() {
        if flag == "--run-job" {
            let Some(config) = args.next() else {
                eprintln!("usage: tulipa-ui --run-job <run-config.json>");
                std::process::exit(2);
            };
            std::process::exit(pipeline::worker_main(&PathBuf::from(config)));
        }
    }
    if let Err(error) = open_window() {
        rfd::MessageDialog::new()
            .set_title("Tulipa")
            .set_description(format!("Tulipa could not start: {error}"))
            .set_level(rfd::MessageLevel::Error)
            .show();
        std::process::exit(1);
    }
}

fn respond(reply: Reply) -> Response<Vec<u8>> {
    let (status, mime, body) = match reply {
        Reply::Json(status, value) => (
            status,
            "application/json; charset=utf-8",
            serde_json::to_vec(&value).unwrap_or_default(),
        ),
        Reply::Bytes { status, mime, body } => (status, mime, body),
    };
    Response::builder()
        .status(status)
        .header("Content-Type", mime)
        .header("Cache-Control", "no-store")
        .header("Access-Control-Allow-Origin", "*")
        .body(body)
        .unwrap_or_else(|_| Response::new(Vec::new()))
}

fn open_window() -> Result<(), Box<dyn std::error::Error>> {
    let state = AppState::load();
    let event_loop = EventLoop::new();
    let window = WindowBuilder::new()
        .with_title("Tulipa Energy Model")
        .with_inner_size(LogicalSize::new(1440.0, 920.0))
        .with_min_inner_size(LogicalSize::new(960.0, 640.0))
        .build(&event_loop)?;
    let protocol_state = state.clone();
    // Keep the WebView2 cache with the settings instead of next to the exe (the repository root).
    let mut web_context = WebContext::new(Some(state.data_dir.join("WebView2")));
    let _webview = WebViewBuilder::new_with_web_context(&mut web_context)
        .with_asynchronous_custom_protocol("tulipa".into(), move |_id, request, responder| {
            let state = protocol_state.clone();
            std::thread::spawn(move || {
                let uri = request.uri();
                let path = uri.path_and_query().map_or("/", |p| p.as_str()).to_owned();
                let api_request = api::Request::new(request.method().as_str(), &path, request.body().clone());
                let reply = handle_safely(&state, &api_request);
                responder.respond(respond(reply));
            });
        })
        .with_devtools(cfg!(debug_assertions))
        .with_url("tulipa://localhost/")
        .build(&window)?;

    event_loop.run(move |event, _, control_flow| {
        *control_flow = ControlFlow::Wait;
        if let Event::WindowEvent { event: WindowEvent::CloseRequested, .. } = event {
            stop_running_jobs(&state);
            *control_flow = ControlFlow::Exit;
        }
    });
}

fn handle_safely(state: &Arc<AppState>, request: &api::Request) -> Reply {
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| api::handle(state, request))) {
        Ok(reply) => reply,
        Err(_) => Reply::Json(500, serde_json::json!({ "error": "internal error while handling the request" })),
    }
}

fn stop_running_jobs(state: &AppState) {
    let ids: Vec<String> = state.jobs.lock().unwrap().keys().cloned().collect();
    for id in ids {
        let _ = jobs::cancel(state, &id);
    }
}
