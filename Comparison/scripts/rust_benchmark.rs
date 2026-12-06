//! Times the Rust port on one input folder and prints one JSON object.
//!
//! Usage: benchmark <input folder> [--repeat N] [--solve-highs] [--gurobi-load]
//!                  [--threads N] [--duckdb-threads N] [--sample-stacks <output file>]
//!                  [--solve-gurobi <output folder>] [--gurobi-threads N]
//!                  [--gurobi-log <log file>]
//!
//! `--solve-gurobi` solves the LP with Gurobi barrier (Method=2, Crossover=0,
//! Threads=`--gurobi-threads`, default 8), saves primal values, the objective
//! breakdown and duals into DuckDB, and exports the solution CSV files to the
//! output folder. Every stage is timed separately.
//!
//! `--threads` sets the build threads (default: the smaller of 8 and 80% of the
//! available threads; 1 builds serially). `--duckdb-threads` overrides the
//! DuckDB thread count, which otherwise follows `--threads`.
//!
//! `--sample-stacks` (Windows only) samples the main thread's call stack every
//! ~5 ms; analyze the output with `profile_report.py`.

use std::error::Error;
use std::time::Instant;

use duckdb::Connection;
use serde_json::json;
use tulipa_energy_model::create_model::{compile_model_with_options, CompileOptions};
use tulipa_energy_model::io::read_csv_folder_inferred;
use tulipa_energy_model::matrix::VariableType;

#[cfg(windows)]
fn peak_memory_bytes() -> Option<u64> {
    #[repr(C)]
    struct ProcessMemoryCounters {
        cb: u32,
        page_fault_count: u32,
        peak_working_set_size: usize,
        working_set_size: usize,
        quota_peak_paged_pool_usage: usize,
        quota_paged_pool_usage: usize,
        quota_peak_non_paged_pool_usage: usize,
        quota_non_paged_pool_usage: usize,
        pagefile_usage: usize,
        peak_pagefile_usage: usize,
    }
    extern "system" {
        fn GetCurrentProcess() -> *mut std::ffi::c_void;
        fn K32GetProcessMemoryInfo(
            process: *mut std::ffi::c_void,
            counters: *mut ProcessMemoryCounters,
            size: u32,
        ) -> i32;
    }
    let size = std::mem::size_of::<ProcessMemoryCounters>() as u32;
    // SAFETY: the structure matches PROCESS_MEMORY_COUNTERS and is sized correctly.
    let mut counters: ProcessMemoryCounters = unsafe { std::mem::zeroed() };
    counters.cb = size;
    let ok = unsafe { K32GetProcessMemoryInfo(GetCurrentProcess(), &mut counters, size) };
    (ok != 0).then_some(counters.peak_working_set_size as u64)
}

#[cfg(not(windows))]
fn peak_memory_bytes() -> Option<u64> {
    None
}

/// Low-overhead wall-clock stack sampler for the main thread, used to split
/// build time between DuckDB, its Rust bindings and our own code. Samples are
/// written raw (return addresses) and symbolized offline.
#[cfg(windows)]
mod sampler {
    use std::ffi::c_void;
    use std::io::Write;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;
    use std::thread::JoinHandle;
    use std::time::Instant;

    const MAX_FRAMES: usize = 192;
    const CONTEXT_FULL: u32 = 0x0010_000B;

    #[repr(C, align(16))]
    struct Context([u8; 1232]);

    impl Context {
        fn get(&self, offset: usize) -> u64 {
            u64::from_le_bytes(self.0[offset..offset + 8].try_into().unwrap())
        }
        fn set(&mut self, offset: usize, value: u64) {
            self.0[offset..offset + 8].copy_from_slice(&value.to_le_bytes());
        }
    }
    const RSP: usize = 0x98;
    const RIP: usize = 0xF8;

    #[repr(C)]
    struct ModuleInfo {
        base: *mut c_void,
        size: u32,
        entry: *mut c_void,
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn GetCurrentProcess() -> *mut c_void;
        fn GetCurrentThread() -> *mut c_void;
        fn DuplicateHandle(
            source_process: *mut c_void,
            source: *mut c_void,
            target_process: *mut c_void,
            target: *mut *mut c_void,
            access: u32,
            inherit: i32,
            options: u32,
        ) -> i32;
        fn CloseHandle(handle: *mut c_void) -> i32;
        fn SuspendThread(thread: *mut c_void) -> u32;
        fn ResumeThread(thread: *mut c_void) -> u32;
        fn GetThreadContext(thread: *mut c_void, context: *mut Context) -> i32;
        fn RtlLookupFunctionEntry(
            pc: u64,
            image_base: *mut u64,
            history: *mut c_void,
        ) -> *mut c_void;
        fn RtlVirtualUnwind(
            handler_type: u32,
            image_base: u64,
            pc: u64,
            function_entry: *mut c_void,
            context: *mut Context,
            handler_data: *mut *mut c_void,
            establisher_frame: *mut u64,
            context_pointers: *mut c_void,
        ) -> *mut c_void;
        fn GetProcessTimes(
            process: *mut c_void,
            creation: *mut u64,
            exit: *mut u64,
            kernel: *mut u64,
            user: *mut u64,
        ) -> i32;
        fn GetModuleHandleW(name: *const u16) -> *mut c_void;
        fn K32GetModuleInformation(
            process: *mut c_void,
            module: *mut c_void,
            info: *mut ModuleInfo,
            size: u32,
        ) -> i32;
        fn Sleep(milliseconds: u32);
    }
    #[link(name = "winmm")]
    extern "system" {
        fn timeBeginPeriod(period: u32) -> u32;
        fn timeEndPeriod(period: u32) -> u32;
    }

    struct Handle(*mut c_void);
    // SAFETY: a thread handle may be used from any thread.
    unsafe impl Send for Handle {}

    pub struct Sampler {
        stop: Arc<AtomicBool>,
        worker: JoinHandle<Vec<(u64, u64, Vec<u64>)>>,
        started: Instant,
    }

    fn process_cpu_100ns() -> u64 {
        let (mut creation, mut exit, mut kernel, mut user) = (0, 0, 0, 0);
        // SAFETY: valid out-pointers for the pseudo process handle.
        unsafe {
            GetProcessTimes(
                GetCurrentProcess(),
                &mut creation,
                &mut exit,
                &mut kernel,
                &mut user,
            )
        };
        kernel + user
    }

    /// Unwinds a suspended thread. Must not allocate: the target may hold the heap lock.
    unsafe fn walk(context: &mut Context, frames: &mut [u64; MAX_FRAMES]) -> usize {
        let mut count = 0;
        while count < MAX_FRAMES {
            let pc = context.get(RIP);
            if pc == 0 {
                break;
            }
            frames[count] = pc;
            count += 1;
            let lookup_pc = if count == 1 { pc } else { pc - 1 };
            let mut image_base = 0u64;
            let entry = RtlLookupFunctionEntry(lookup_pc, &mut image_base, std::ptr::null_mut());
            if entry.is_null() {
                let rsp = context.get(RSP);
                if rsp == 0 {
                    break;
                }
                context.set(RIP, *(rsp as *const u64));
                context.set(RSP, rsp + 8);
            } else {
                let mut handler_data = std::ptr::null_mut();
                let mut establisher = 0u64;
                RtlVirtualUnwind(
                    0,
                    image_base,
                    pc,
                    entry,
                    context,
                    &mut handler_data,
                    &mut establisher,
                    std::ptr::null_mut(),
                );
            }
        }
        count
    }

    impl Sampler {
        pub fn start(interval_ms: u32) -> Self {
            let mut target = std::ptr::null_mut();
            // SAFETY: duplicating the current thread pseudo-handle into a real handle.
            let ok = unsafe {
                DuplicateHandle(
                    GetCurrentProcess(),
                    GetCurrentThread(),
                    GetCurrentProcess(),
                    &mut target,
                    0,
                    0,
                    2, // DUPLICATE_SAME_ACCESS
                )
            };
            assert!(ok != 0, "DuplicateHandle failed");
            let target = Handle(target);
            let stop = Arc::new(AtomicBool::new(false));
            let started = Instant::now();
            let flag = Arc::clone(&stop);
            let worker = std::thread::spawn(move || {
                let target = target;
                let mut samples = Vec::with_capacity(1 << 16);
                let mut frames = [0u64; MAX_FRAMES];
                let mut context = Context([0; 1232]);
                // SAFETY: plain Win32 calls; the target thread is always resumed
                // before anything here allocates.
                unsafe {
                    timeBeginPeriod(1);
                    while !flag.load(Ordering::Relaxed) {
                        Sleep(interval_ms);
                        context.0.fill(0);
                        context.0[0x30..0x34].copy_from_slice(&CONTEXT_FULL.to_le_bytes());
                        if SuspendThread(target.0) == u32::MAX {
                            break;
                        }
                        let count = if GetThreadContext(target.0, &mut context) != 0 {
                            walk(&mut context, &mut frames)
                        } else {
                            0
                        };
                        ResumeThread(target.0);
                        let elapsed = started.elapsed().as_nanos() as u64;
                        samples.push((elapsed, process_cpu_100ns(), frames[..count].to_vec()));
                    }
                    timeEndPeriod(1);
                    CloseHandle(target.0);
                }
                samples
            });
            Sampler {
                stop,
                worker,
                started,
            }
        }

        pub fn finish(self, path: &str) -> std::io::Result<()> {
            self.stop.store(true, Ordering::Relaxed);
            let samples = self.worker.join().expect("sampler thread panicked");
            let mut info = ModuleInfo {
                base: std::ptr::null_mut(),
                size: 0,
                entry: std::ptr::null_mut(),
            };
            // SAFETY: querying our own executable module.
            unsafe {
                K32GetModuleInformation(
                    GetCurrentProcess(),
                    GetModuleHandleW(std::ptr::null()),
                    &mut info,
                    std::mem::size_of::<ModuleInfo>() as u32,
                );
            }
            let mut out = std::io::BufWriter::new(std::fs::File::create(path)?);
            writeln!(
                out,
                "module {:x} {:x} {:.6}",
                info.base as u64,
                info.size,
                self.started.elapsed().as_secs_f64()
            )?;
            for (time, cpu, frames) in samples {
                write!(out, "{time} {cpu}")?;
                for frame in frames {
                    write!(out, " {frame:x}")?;
                }
                writeln!(out)?;
            }
            out.flush()
        }
    }
}

fn main() -> Result<(), Box<dyn Error>> {
    let script_started_unix = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)?
        .as_secs_f64();
    let process_start = Instant::now();
    let args: Vec<String> = std::env::args().skip(1).collect();
    let folder = args
        .first()
        .ok_or("usage: benchmark <input folder> [options]")?;
    let repeat: usize = match args.iter().position(|a| a == "--repeat") {
        Some(i) => args.get(i + 1).ok_or("--repeat needs a value")?.parse()?,
        None => 1,
    };
    if repeat == 0 {
        return Err("--repeat must be at least 1".into());
    }
    let solve_highs = args.iter().any(|a| a == "--solve-highs");
    let gurobi_load = args.iter().any(|a| a == "--gurobi-load");
    let value_of = |flag: &str| -> Result<Option<String>, Box<dyn Error>> {
        match args.iter().position(|a| a == flag) {
            Some(i) => Ok(Some(
                args.get(i + 1)
                    .ok_or_else(|| format!("{flag} needs a value"))?
                    .clone(),
            )),
            None => Ok(None),
        }
    };
    let solve_gurobi = value_of("--solve-gurobi")?;
    let gurobi_threads: i64 = value_of("--gurobi-threads")?
        .map(|v| v.parse())
        .transpose()?
        .unwrap_or(8);
    let gurobi_log = value_of("--gurobi-log")?;
    let sample_stacks = match args.iter().position(|a| a == "--sample-stacks") {
        Some(i) => Some(
            args.get(i + 1)
                .ok_or("--sample-stacks needs a path")?
                .clone(),
        ),
        None => None,
    };
    let duckdb_threads: Option<usize> = match args.iter().position(|a| a == "--duckdb-threads") {
        Some(i) => Some(
            args.get(i + 1)
                .ok_or("--duckdb-threads needs a value")?
                .parse()?,
        ),
        None => None,
    };
    let mut options = CompileOptions {
        duckdb_threads,
        ..CompileOptions::default()
    };
    if let Some(i) = args.iter().position(|a| a == "--threads") {
        options.threads = args.get(i + 1).ok_or("--threads needs a value")?.parse()?;
        if options.threads == 0 {
            return Err("--threads must be at least 1".into());
        }
    }
    #[cfg(windows)]
    let sampler = sample_stacks.as_ref().map(|_| sampler::Sampler::start(5));
    #[cfg(not(windows))]
    if sample_stacks.is_some() {
        return Err("--sample-stacks is only supported on Windows".into());
    }

    let mut load_seconds = Vec::new();
    let mut build_seconds = Vec::new();
    let mut phase_seconds = Vec::new();
    let mut duckdb_version = String::new();
    let mut compiled = None;
    for _ in 0..repeat {
        // Release the previous model before building the next one.
        drop(compiled.take());
        let connection = Connection::open_in_memory()?;
        if let Some(threads) = duckdb_threads {
            connection.execute_batch(&format!("SET threads = {threads}"))?;
        }
        let start = Instant::now();
        read_csv_folder_inferred(&connection, folder)?;
        load_seconds.push(start.elapsed().as_secs_f64());
        let start = Instant::now();
        let (model, phases) = compile_model_with_options(&connection, &options)?;
        build_seconds.push(start.elapsed().as_secs_f64());
        phase_seconds.push(phases);
        duckdb_version = connection.query_row("SELECT version()", [], |row| row.get(0))?;
        compiled = Some((connection, model));
    }
    #[cfg(windows)]
    if let (Some(sampler), Some(path)) = (sampler, sample_stacks.as_ref()) {
        sampler.finish(path)?;
    }
    let duckdb_threads_used: i64 = compiled
        .as_ref()
        .expect("repeat is at least 1")
        .0
        .query_row("SELECT current_setting('threads')", [], |row| row.get(0))?;
    let (connection, compiled) = compiled.expect("repeat is at least 1");
    let model = &compiled.model;
    let integers = model
        .variables
        .iter()
        .filter(|v| v.kind == VariableType::Integer)
        .count();
    let anonymous_rows = model
        .constraints
        .iter()
        .filter(|row| row.name.is_empty())
        .count();

    let mut result = json!({
        "implementation": "rust",
        "script_started_unix": script_started_unix,
        "input": folder,
        "repeat": repeat,
        "load_seconds": load_seconds,
        "build_seconds": build_seconds,
        "phase_seconds": phase_seconds,
        "duckdb_version": duckdb_version,
        "build_threads": options.threads,
        "duckdb_threads": duckdb_threads_used,
        "variables": model.variables.len(),
        "integer_variables": integers,
        "constraints": model.constraints.len(),
        "anonymous_constraints": anonymous_rows,
        "nonzeros": model.values.len(),
        "objective_constant": model.objective_constant,
        "peak_memory_bytes_after_build": peak_memory_bytes(),
    });

    if let Some(output) = solve_gurobi.as_ref() {
        use tulipa_energy_model::io::export_solution_to_csv_files;
        use tulipa_energy_model::solve_model::gurobi::GurobiSolver;
        use tulipa_energy_model::solve_model::save_solution;
        let mut parameters = toml::Table::new();
        parameters.insert("Method".into(), toml::Value::Integer(2));
        parameters.insert("Crossover".into(), toml::Value::Integer(0));
        parameters.insert("Threads".into(), toml::Value::Integer(gurobi_threads));
        parameters.insert("LogToConsole".into(), toml::Value::Integer(0));
        if let Some(log) = gurobi_log.as_ref() {
            if let Some(parent) = std::path::Path::new(log).parent() {
                std::fs::create_dir_all(parent)?;
            }
            parameters.insert("LogFile".into(), toml::Value::String(log.clone()));
        }
        let solver = GurobiSolver { parameters };
        let (solved, timings) = solver.solve_with_timings(model)?;
        let memory_after_solve = peak_memory_bytes();
        let solution = solved
            .solution
            .as_ref()
            .ok_or_else(|| format!("Gurobi returned no solution: {}", solved.solver_status))?;
        let start = Instant::now();
        save_solution(&connection, &compiled, solution, true)?;
        let save_seconds = start.elapsed().as_secs_f64();
        let start = Instant::now();
        std::fs::create_dir_all(output)?;
        export_solution_to_csv_files(&connection, output)?;
        let export_seconds = start.elapsed().as_secs_f64();
        result["gurobi_solve"] = json!({
            "threads": gurobi_threads,
            "method": "barrier",
            "crossover": 0,
            "status": solved.solver_status,
            "objective": solution.objective,
            "barrier_iterations": timings.barrier_iterations,
            "environment_seconds": timings.environment,
            "load_seconds": timings.load,
            "optimize_seconds": timings.optimize,
            "extract_seconds": timings.extract,
            "save_solution_seconds": save_seconds,
            "export_seconds": export_seconds,
            "peak_memory_bytes_after_solve": memory_after_solve,
        });
    }

    if gurobi_load {
        {
            use tulipa_energy_model::solve_model::gurobi::GurobiSolver;
            let mut parameters = toml::Table::new();
            parameters.insert("OutputFlag".into(), toml::Value::Integer(0));
            let solver = GurobiSolver { parameters };
            let start = Instant::now();
            let outcome = solver.load_without_optimizing(model);
            let seconds = start.elapsed().as_secs_f64();
            result["gurobi_load"] = match outcome {
                Ok(size) => json!({
                    "ok": true,
                    "seconds": seconds,
                    "variables": size.variables,
                    "constraints": size.constraints,
                    "nonzeros": size.nonzeros,
                }),
                Err(error) => {
                    json!({ "ok": false, "seconds": seconds, "error": error.to_string() })
                }
            };
        }
    }

    if solve_highs {
        #[cfg(feature = "highs-solver")]
        {
            use tulipa_energy_model::solve_model::{highs::HighsSolver, Solver};
            let mut parameters = tulipa_energy_model::default_parameters("HiGHS");
            parameters.insert("output_flag".into(), toml::Value::Boolean(false));
            let solver = HighsSolver { parameters };
            let start = Instant::now();
            let solved = solver.solve(model)?;
            result["highs_solve"] = json!({
                "seconds": start.elapsed().as_secs_f64(),
                "status": solved.solver_status,
                "objective": solved.solution.as_ref().map(|s| s.objective),
            });
        }
        #[cfg(not(feature = "highs-solver"))]
        {
            result["highs_solve"] = json!({ "error": "built without highs-solver" });
        }
    }

    result["peak_memory_bytes"] = json!(peak_memory_bytes());
    result["process_seconds"] = json!(process_start.elapsed().as_secs_f64());
    println!("{}", serde_json::to_string(&result)?);
    Ok(())
}
