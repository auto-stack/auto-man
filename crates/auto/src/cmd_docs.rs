//! `auto docs` (Plan 435 P8-1/D13) —— schema 驱动文档生成 CLI。
//!
//! `auto docs gen` 再生成两份产物(等价于测试内 DOCS_GEN_UPDATE /
//! KITCHEN_SINK_UPDATE 环境变量路径,走同一库实现 ui_gen::docs_gen):
//! - docs/components/core.md —— 核心组件参考
//! - kitchen-sink.at —— demo 页(PLAN-590:widgets-gallery 迁 auto-os 顶层,
//!   落点经 `resolve_os_top_dir` 解析序定位——env AUTO_OS_ROOT → 兄弟 →
//!   主检出;CWD 相对旧路径已随迁移失效,不再写本仓)
//!
//! 生成后请复核 diff;kitchen-sink 变更需同步重采样 gallery golden。

use clap::Subcommand;
use miette::Result;

#[derive(Subcommand, Debug)]
pub enum DocsAction {
    /// Regenerate schema-driven docs artifacts (core.md + kitchen-sink.at)
    Gen {
        /// Only generate this artifact (core | kitchen-sink); default both
        #[arg(long)]
        only: Option<String>,
    },
}

pub fn run(action: DocsAction) -> Result<()> {
    let _ = action;
    Err(miette::miette!(
        "`auto docs` belongs to auto-ui / auto-ui-tool: schema docs generation (ui_gen::docs_gen) is not linked in `auto`"
    ))
}
