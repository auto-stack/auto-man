//! `auto serve`/`auto req` command handlers (legacy AutoVM daemon/client retired in PLAN-1317).

pub(crate) struct ServeArgs {
    pub(crate) foreground: bool,
    pub(crate) stdio: bool,
    pub(crate) pipe_name: String,
    pub(crate) max_sessions: usize,
    pub(crate) timeout: u64,
}

pub(crate) fn serve(a: ServeArgs) -> miette::Result<()> {
    let _ = (a.foreground, a.stdio, a.pipe_name, a.max_sessions, a.timeout);
    Err(miette::miette!(
        "ace.req/vm-retired: legacy AutoVM daemon (`auto serve`) retired by PLAN-1317"
    ))
}

pub(crate) struct ReqArgs {
    pub(crate) session: Option<String>,
    pub(crate) pipe_name: String,
    pub(crate) new_session: bool,
    pub(crate) inspect: bool,
    pub(crate) reset: bool,
    pub(crate) delete: bool,
    pub(crate) snapshot: bool,
    pub(crate) list: bool,
    pub(crate) json: bool,
    pub(crate) code: Option<String>,
}

pub(crate) fn req(a: ReqArgs) -> miette::Result<()> {
    let _ = (
        a.session,
        a.pipe_name,
        a.new_session,
        a.inspect,
        a.reset,
        a.delete,
        a.snapshot,
        a.list,
        a.json,
        a.code,
    );
    Err(miette::miette!(
        "ace.req/vm-retired: legacy AutoVM client (`auto req`) retired by PLAN-1317"
    ))
}
