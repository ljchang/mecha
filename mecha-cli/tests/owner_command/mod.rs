use std::process::Command;

/// Start at the owner's terminal even when an agent is running cargo.
pub fn mecha() -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_mecha"));
    command
        .env("MECHA_SESSION_KIND", "test")
        .env_remove("MECHA_OUTBOX_DIR")
        .env_remove("CLAUDECODE")
        .env_remove("AI_AGENT")
        .env_remove("CODEX_THREAD_ID")
        .env_remove("CODEX_SESSION_ID")
        .env_remove("CODEX_TOOL_CALL_ID");
    command
}
