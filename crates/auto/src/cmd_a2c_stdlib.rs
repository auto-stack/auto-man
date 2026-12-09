use miette::Result;

pub fn run() -> Result<()> {
    Err(miette::miette!(
        "ace.trans/retired: legacy C stdlib transpiler (`CTrans`) retired by PLAN-1317"
    ))
}
