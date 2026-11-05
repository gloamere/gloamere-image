mod support;
use light_image_tool::{Cancellation, ToolError, provenance::inspect_snapshot};
use std::{
    path::PathBuf,
    time::{Duration, Instant},
};

#[test]
#[ignore = "requires cargo build --workspace --examples; actual Windows process fault injection"]
fn actual_worker_faults_are_errors_cancel_timeout_and_recover() {
    let target = support::profile_dir();
    let dir = tempfile::tempdir().unwrap();
    let fixture = include_bytes!("fixtures/provenance/C.jpg");
    let baseline = light_image_tool::memory::in_use();
    let mut results = Vec::new();
    for mode in [
        "malformed",
        "oversize",
        "crash",
        "identity",
        "memory",
        "hang",
        "blocked-input",
    ] {
        let helper = dir.path().join(format!("fault-{mode}.exe"));
        std::fs::copy(target.join("examples/fault_worker.exe"), &helper).unwrap();
        let cancel = Cancellation::default();
        let (ready_tx, ready_rx) = std::sync::mpsc::sync_channel(1);
        if mode == "blocked-input" {
            let token = cancel.clone();
            let marker = helper.with_extension("ready");
            std::thread::spawn(move || {
                let started = Instant::now();
                while !marker.is_file() && started.elapsed() < Duration::from_secs(6) {
                    std::thread::sleep(Duration::from_millis(5));
                }
                let entered = marker.is_file();
                std::thread::sleep(Duration::from_millis(150));
                let requested = Instant::now();
                token.cancel();
                let _ = ready_tx.send((entered, requested));
            });
        }
        let bytes = if mode == "blocked-input" {
            // Exceeds the measured Windows anonymous pipe buffer (4 KiB) by 512x.
            // Keep this an IPC-cancellation test, rather than a 32 MiB Debug hash benchmark.
            vec![7; 2 * 1024 * 1024]
        } else {
            fixture.to_vec()
        };
        let payload_bytes = bytes.len();
        let mut peer_ready = None;
        let mut cancellation_response_ms = None;
        let mut memory_probe = None;
        let start = Instant::now();
        let result = inspect_snapshot(bytes, &helper, &cancel);
        let elapsed = start.elapsed();
        let error = result.expect_err(mode);
        if mode == "blocked-input" {
            assert!(matches!(error, ToolError::Cancelled));
            let (entered, requested) = ready_rx.recv_timeout(Duration::from_secs(1)).unwrap();
            let response = requested.elapsed();
            peer_ready = Some(entered);
            cancellation_response_ms = Some(response.as_millis());
            assert!(
                entered,
                "cancellation must exercise an actual blocked IPC peer"
            );
            assert!(response < Duration::from_millis(750));
            assert!(elapsed < Duration::from_secs(6));
        } else if mode == "hang" {
            assert!(elapsed >= Duration::from_secs(20) && elapsed < Duration::from_secs(23));
        } else {
            assert!(elapsed < Duration::from_secs(5), "{mode} {elapsed:?}");
        }
        if mode == "memory" {
            let marker = helper.with_extension("memory.json");
            let metadata = std::fs::symlink_metadata(&marker)
                .expect("memory fault must report the actual job and allocation result");
            assert!(metadata.file_type().is_file() && metadata.len() <= 4096);
            let proof: serde_json::Value =
                serde_json::from_slice(&std::fs::read(marker).unwrap()).unwrap();
            #[cfg(windows)]
            {
                use windows_sys::Win32::System::JobObjects::JOB_OBJECT_LIMIT_PROCESS_MEMORY;
                assert_eq!(proof["platform"], "windows");
                assert_eq!(proof["probe_supported"], true);
                assert_eq!(proof["job_query_succeeded"], true, "{proof}");
                assert!(proof["job_query_error"].is_null(), "{proof}");
                assert_ne!(
                    proof["job_limit_flags"].as_u64().unwrap()
                        & u64::from(JOB_OBJECT_LIMIT_PROCESS_MEMORY),
                    0,
                    "{proof}"
                );
                assert_eq!(proof["process_memory_limit_enabled"], true);
                let limit = proof["process_memory_limit_bytes"].as_u64().unwrap();
                assert_eq!(limit, 512 * 1024 * 1024, "{proof}");
                assert_eq!(proof["allocation_attempted"], true, "{proof}");
                assert_eq!(
                    proof["requested_commit_bytes"].as_u64().unwrap(),
                    limit + 64 * 1024,
                    "{proof}"
                );
                assert_eq!(proof["allocation_denied"], true, "{proof}");
                assert_ne!(proof["allocation_error"].as_u64().unwrap(), 0, "{proof}");
                assert!(proof["unexpected_allocation_released"].is_null());
                assert_eq!(proof["physical_pages_touched"], false);
            }
            #[cfg(not(windows))]
            {
                assert_eq!(proof["probe_supported"], false);
                assert_eq!(proof["allocation_attempted"], false);
                assert!(proof["boundary"].is_string());
            }
            memory_probe = Some(proof);
        }
        let release_start = Instant::now();
        while light_image_tool::memory::in_use() != baseline
            && release_start.elapsed() < Duration::from_secs(2)
        {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(
            light_image_tool::memory::in_use(),
            baseline,
            "IPC snapshot retained after {mode}"
        );
        results.push(serde_json::json!({"mode":mode,"payload_bytes":payload_bytes,"peer_ready":peer_ready,"cancellation_response_ms":cancellation_response_ms,"memory_probe":memory_probe,"elapsed_ms":elapsed.as_millis(),"error":error.to_string(),"snapshot_budget_released":true}));
    }
    let report = inspect_snapshot(
        fixture.to_vec(),
        &target.join("gloamere-image-worker.exe"),
        &Cancellation::default(),
    )
    .unwrap();
    assert_eq!(
        report.signature,
        light_image_tool::provenance::CheckState::Passed
    );
    let report = serde_json::json!({"faults":results,"real_sdk_recovered":true});
    let output_root = std::env::var_os("GLOAMERE_TEST_OUTPUT")
        .map(PathBuf::from)
        .unwrap_or_else(|| dir.path().to_path_buf());
    assert!(
        output_root.is_absolute(),
        "GLOAMERE_TEST_OUTPUT must be an absolute artifact directory"
    );
    let output = output_root.join("checkpoint-2/worker-fault-results.json");
    std::fs::create_dir_all(output.parent().unwrap()).unwrap();
    std::fs::write(output, serde_json::to_vec_pretty(&report).unwrap()).unwrap();
    println!("{report}");
}
