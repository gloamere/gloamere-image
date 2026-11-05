//! Test-only IPC peer: never shipped with the product.
use std::io::{Read, Write};
fn main() {
    let path = std::env::current_exe().unwrap();
    let mode = path.file_stem().unwrap().to_string_lossy();
    if mode.contains("blocked-input") {
        std::fs::write(
            path.with_extension("ready"),
            b"own worker entered blocked input mode",
        )
        .unwrap();
        std::thread::sleep(std::time::Duration::from_secs(120));
        return;
    }
    let mut size = [0; 8];
    std::io::stdin().read_exact(&mut size).unwrap();
    let mut bytes = vec![0; u64::from_le_bytes(size) as usize];
    std::io::stdin().read_exact(&mut bytes).unwrap();
    if mode.contains("crash") {
        std::process::exit(7);
    } else if mode.contains("oversize") {
        std::io::stdout()
            .write_all(&vec![b'x'; 64 * 1024 + 1])
            .unwrap();
    } else if mode.contains("hang") {
        std::thread::sleep(std::time::Duration::from_secs(120));
    } else if mode.contains("memory") {
        let marker = memory_probe();
        let mut output = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(path.with_extension("memory.json"))
            .unwrap();
        serde_json::to_writer(&mut output, &marker).unwrap();
        output.flush().unwrap();
        std::process::exit(8);
    } else if mode.contains("identity") {
        let report = light_image_tool::provenance::EvidenceReport::incomplete(
            "wrong-file-hash".into(),
            "test-only forged identity",
        );
        serde_json::to_writer(std::io::stdout(), &report).unwrap();
    } else {
        std::io::stdout().write_all(b"{ malformed JSON").unwrap();
    }
}

#[cfg(windows)]
fn memory_probe() -> serde_json::Value {
    use windows_sys::Win32::{
        Foundation::GetLastError,
        System::{
            JobObjects::{
                JOB_OBJECT_LIMIT_PROCESS_MEMORY, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
                JobObjectExtendedLimitInformation, QueryInformationJobObject,
            },
            Memory::{
                MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, PAGE_READWRITE, VirtualAlloc, VirtualFree,
            },
        },
    };
    let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { std::mem::zeroed() };
    // NULL queries this worker's immediate job, after the parent has sent its IPC input.
    let queried = unsafe {
        QueryInformationJobObject(
            std::ptr::null_mut(),
            JobObjectExtendedLimitInformation,
            (&mut limits as *mut JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
            std::mem::size_of_val(&limits) as u32,
            std::ptr::null_mut(),
        )
    } != 0;
    let query_error = (!queried).then(|| unsafe { GetLastError() });
    let limit_enabled =
        limits.BasicLimitInformation.LimitFlags & JOB_OBJECT_LIMIT_PROCESS_MEMORY != 0;
    let mut marker = serde_json::json!({
        "platform": "windows",
        "probe_supported": true,
        "job_query_succeeded": queried,
        "job_query_error": query_error,
        "job_limit_flags": limits.BasicLimitInformation.LimitFlags,
        "process_memory_limit_enabled": limit_enabled,
        "process_memory_limit_bytes": limits.ProcessMemoryLimit,
        "allocation_attempted": false,
        "requested_commit_bytes": 0,
        "allocation_denied": false,
        "allocation_error": null,
        "unexpected_allocation_released": null,
        "physical_pages_touched": false
    });
    if queried && limit_enabled && limits.ProcessMemoryLimit == 512 * 1024 * 1024 {
        let requested = limits.ProcessMemoryLimit + 64 * 1024;
        // Commit accounting is checked without touching pages or exercising the Debug heap.
        let allocation = unsafe {
            VirtualAlloc(
                std::ptr::null(),
                requested,
                MEM_RESERVE | MEM_COMMIT,
                PAGE_READWRITE,
            )
        };
        let error = allocation.is_null().then(|| unsafe { GetLastError() });
        let released = if allocation.is_null() {
            None
        } else {
            Some(unsafe { VirtualFree(allocation, 0, MEM_RELEASE) } != 0)
        };
        marker["allocation_attempted"] = true.into();
        marker["requested_commit_bytes"] = requested.into();
        marker["allocation_denied"] = allocation.is_null().into();
        marker["allocation_error"] = serde_json::json!(error);
        marker["unexpected_allocation_released"] = serde_json::json!(released);
    }
    marker
}

#[cfg(not(windows))]
fn memory_probe() -> serde_json::Value {
    serde_json::json!({
        "platform": std::env::consts::OS,
        "probe_supported": false,
        "allocation_attempted": false,
        "boundary": "Windows Job Object memory enforcement is not verified on this platform"
    })
}
