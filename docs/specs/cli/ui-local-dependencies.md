# UI 生成请求的本地依赖

[AutoOS PLAN-062](../../../../auto-os/docs/plans/archive/062-linux-native-rqhost-admission.md) 在 Windows 上核验此合同。

项目声明求值后，Pac 保存本地依赖的名字及相对路径。未指定路径时保留空值，其他来源不混入本地根清单。生成器使用这份清单。扫描和筛选原生目标只改变构建目标，不能使已有组件从 UI 生成请求消失。

回归用例为 auto-man-runtime 的 generation_request_adapter::tests::ui_dependencies_survive_native_target_selection。声明 components 后，即使原生主目标选择清空目标，生成请求仍应保留 components 和 ../components。
