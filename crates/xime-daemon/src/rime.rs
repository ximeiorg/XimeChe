//! 输入法引擎封装。
//!
//! 具体后端由 `xime-rime` 的 feature 决定（见本 crate 的 `librime` /
//! `libxime` feature），本模块只跟后端无关的 [`xime_rime::RimeEngine`] 门面
//! 打交道，不再直接引用 C API。
//!
//! 为什么不用 `RimeEngine` 裸类型：daemon 的大部分调用点都在 `wayland.rs`，
//! 那里只关心「当前有没有会话、按键结果、上下文/候选」。这里保留一层薄包装，
//! 把「初始化失败」表示成 `Option`（老代码的语义：引擎不可用时 daemon 仍要
//! 活着，托盘/设置页才能提示用户），并把设置项（如 ascii_mode）统一成
//! 后端无关的读写。

use tracing::{debug, error, warn};
use xime_config::get_data_dirs;
use xime_rime::{CandidateList, Composition, RimeEngine as Engine, RimeEngineStatus};

use crate::get_config_dir;

pub struct RimeEngine {
    engine: Option<Engine>,
}

impl RimeEngine {
    pub fn new() -> Self {
        let config_dir = get_config_dir();
        if !config_dir.exists() {
            std::fs::create_dir_all(&config_dir).expect("Failed to create config directory");
            debug!("Created config directory: {}", config_dir.display());
        }

        let (shared_data_dir, _) = get_data_dirs();
        #[allow(unused_mut)]
        let mut engine = match Engine::new(&shared_data_dir, &config_dir, "Xime") {
            Ok(engine) => engine,
            Err(e) => {
                error!("Failed to initialize Rime: {}", e);
                return Self { engine: None };
            }
        };

        // 与旧实现一致：librime 初始化之后做一次全量部署（initialize 只建
        // 运行时，不部署词典）。
        //
        // libxime 不同：`initialize` 已经用独立实例把首次部署放到后台线程
        // （避免阻塞宿主主线程），这里再同步 deploy 会和后台线程抢同一个
        // 数据目录。启动期交给后台；托盘「重新部署」走的 `redeploy` 仍是
        // 同步的（xime-rime 的 `start_maintenance(true)`）。
        #[cfg(feature = "librime")]
        {
            if engine.deploy() {
                debug!("Rime deployed");
            } else {
                warn!("Rime deploy failed");
            }
        }
        #[cfg(feature = "libxime")]
        debug!("Rime (libxime) 首次部署由 initialize 在后台执行");

        Self {
            engine: Some(engine),
        }
    }

    /// 引擎是否可用（初始化失败时为 false，daemon 继续运行）。
    pub fn is_ready(&self) -> bool {
        self.engine.is_some()
    }

    pub fn process_key(&mut self, keycode: i32, modifiers: i32) -> bool {
        self.engine
            .as_mut()
            .is_some_and(|engine| engine.process_key(keycode, modifiers))
    }

    pub fn toggle_ascii_mode(&mut self) -> bool {
        let next = !self.get_ascii_mode();
        if let Some(engine) = self.engine.as_mut() {
            engine.set_option("ascii_mode", next);
        }
        debug!("Set ascii_mode to {}", next);
        next
    }

    /// 当前中英状态。
    ///
    /// 读的是会话里的 `ascii_mode` 选项而不是 `RimeStatus.is_ascii_mode`：
    /// libxime 后端的 status 目前不携带该字段（恒 false），而选项读写两边都
    /// 支持。librime 的值本来就来自同一处。
    pub fn get_ascii_mode(&self) -> bool {
        self.engine
            .as_ref()
            .and_then(|engine| engine.get_option("ascii_mode"))
            .unwrap_or(false)
    }

    /// 丢弃当前会话未上屏的组合内容（启停输入法时调用）。
    pub fn clear_composition(&mut self) {
        if let Some(engine) = self.engine.as_mut() {
            engine.clear_composition();
        }
    }

    pub fn get_current_schema(&self) -> Option<String> {
        self.engine
            .as_ref()
            .and_then(|engine| engine.get_current_schema())
    }

    /// 可切换方案列表 (id, 显示名)（托盘菜单用）。
    ///
    /// `xime-rime` 的 `get_schema_list` 在后端内部完成解析：librime 走
    /// `RimeGetSchemaList`，libxime 扫用户目录的 `*.schema.yaml`，返回的
    /// 都是 `(id, name)`，调用方不再需要 levers / SwitcherSettings。
    pub fn available_schemas(&self) -> Vec<(String, String)> {
        self.engine
            .as_ref()
            .map(Engine::get_schema_list)
            .unwrap_or_default()
    }

    pub fn select_schema(&mut self, schema_id: &str) -> bool {
        let Some(engine) = self.engine.as_mut() else {
            return false;
        };
        match engine.select_schema(schema_id) {
            true => {
                debug!("Selected schema: {}", schema_id);
                true
            }
            false => {
                error!("Failed to select schema {}", schema_id);
                false
            }
        }
    }

    /// 关闭会话 → 执行 levers 词典操作（导出/导入要求 userdb 独占）→ 重建会话。
    ///
    /// `xime-rime` 负责两套后端的一致语义：librime 关闭会话释放 LevelDB 锁，
    /// libxime 销毁会话释放内存态；重建后都会恢复用户选中的方案。
    /// **正在输入的 composition 会丢**（设置页词典操作与打字互斥的代价）。
    pub fn with_user_dict_closed<T>(
        &mut self,
        op: impl FnOnce() -> Result<T, String>,
    ) -> Result<T, String> {
        let Some(engine) = self.engine.as_mut() else {
            return Err("Rime 未初始化".to_string());
        };
        engine.with_user_dict_closed(op)
    }

    pub fn redeploy(&mut self) {
        let _ = self.redeploy_with_result();
    }

    /// 重新部署并返回是否成功（托盘「重新部署」后发桌面通知用）。
    pub fn redeploy_with_result(&mut self) -> bool {
        debug!("Redeploying Rime...");
        let Some(engine) = self.engine.as_mut() else {
            return false;
        };
        let result = engine.redeploy();
        if result {
            debug!("Rime redeployed successfully");
        } else {
            warn!("Rime deploy failed");
        }
        result
    }

    // ---- 以下为按键路径用的会话视图 ----

    pub fn get_status(&self) -> Option<RimeEngineStatus> {
        self.engine.as_ref().and_then(Engine::get_status)
    }

    pub fn get_input(&self) -> Option<String> {
        self.engine.as_ref().and_then(Engine::get_input)
    }

    pub fn get_commit(&self) -> Option<String> {
        self.engine.as_ref().and_then(Engine::get_commit)
    }

    pub fn get_composition(&self) -> Option<Composition> {
        self.engine.as_ref().and_then(Engine::get_composition)
    }

    pub fn get_candidates(&self) -> CandidateList {
        self.engine
            .as_ref()
            .map(Engine::get_candidates)
            .unwrap_or_default()
    }
}

impl Default for RimeEngine {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    // rime 是进程级全局库，setup/finalize 非线程安全，测试必须串行执行。
    static RIME_TEST_LOCK: Mutex<()> = Mutex::new(());

    /// 最小可部署方案：CI 的干净 HOME 没有安装 rime-wubi 数据，
    /// 直接对空目录 `redeploy` 会失败。这里只补一个最小方案夹具，
    /// 已装有真实方案（本地开发机）时不写任何文件。
    fn ensure_test_schema(rime_dir: &std::path::Path) {
        std::fs::create_dir_all(rime_dir).expect("create test rime dir");
        let has_schema = std::fs::read_dir(rime_dir)
            .map(|rd| {
                rd.filter_map(Result::ok)
                    .any(|e| e.file_name().to_string_lossy().ends_with(".schema.yaml"))
            })
            .unwrap_or(false);
        let default_yaml = rime_dir.join("default.yaml");
        if !default_yaml.exists() {
            std::fs::write(
                &default_yaml,
                "config_version: \"0.36\"\nschema_list:\n  - schema: test\nmenu:\n  page_size: 5\n",
            )
            .expect("write test default.yaml");
        }
        if !has_schema {
            std::fs::write(
                rime_dir.join("test.schema.yaml"),
                r#"
schema:
  schema_id: test
  name: test
  version: "1.0"
switches:
  - name: ascii_mode
    reset: 0
    states: [ 中文, 英文 ]
engine:
  processors:
    - ascii_composer
    - key_binder
    - speller
    - punctuator
    - selector
    - navigator
    - express_editor
  segmentors:
    - ascii_segmentor
    - abc_segmentor
    - punct_segmentor
    - fallback_segmentor
  translators:
    - punct_translator
    - table_translator
  filters:
    - uniquifier
speller:
  alphabet: "abcdefghijklmnopqrstuvwxyz"
  delimiter: " '"
  max_code_length: 4
translator:
  dictionary: test
punctuator:
  import_preset: default
key_binder:
  import_preset: default
recognizer:
  import_preset: default
"#,
            )
            .expect("write test schema");
            std::fs::write(
                rime_dir.join("test.dict.yaml"),
                "---\nname: test\nversion: \"1.0\"\nsort: by_weight\n...\na\t工\n",
            )
            .expect("write test dictionary");
        }
    }

    fn init_test_paths() {
        // 注入与 daemon 一致的 rime paths（统一 single dir，仅 rime-wubi）
        let home = std::env::var("HOME").unwrap_or_else(|_| "/".to_string());
        let rime_dir = std::path::PathBuf::from(&home).join(".config/xime/rime");
        assert!(
            !rime_dir.starts_with("/usr/share/rime-data"),
            "should not use system librime-data dir: {}",
            rime_dir.display()
        );
        ensure_test_schema(&rime_dir);
        let _ = xime_config::set_rime_paths(xime_config::RimePaths {
            shared_data_dir: rime_dir.clone(),
            user_data_dir: rime_dir,
        });
    }

    #[test]
    fn test_deploy_contains_only_wubi_schemas() {
        let _guard = RIME_TEST_LOCK.lock().unwrap();
        init_test_paths();

        let engine = RimeEngine::new();
        assert!(engine.is_ready(), "Rime engine should initialize");
        let build_dir = get_config_dir().join("build");
        let schemas: Vec<_> = std::fs::read_dir(&build_dir)
            .map(|rd| {
                rd.filter_map(Result::ok)
                    .filter(|e| {
                        e.path()
                            .file_name()
                            .map(|f| f.to_string_lossy().ends_with(".schema.yaml"))
                            .unwrap_or(false)
                    })
                    .map(|e| e.file_name().to_string_lossy().to_string())
                    .collect()
            })
            .unwrap_or_default();
        println!("deployed schemas: {:?}", schemas);
        // 不应包含系统内置方案 stroke
        assert!(
            !schemas.iter().any(|s| s.contains("stroke")),
            "system librime-data schema stroke should not be deployed: {:?}",
            schemas
        );
    }

    /// 托盘「重新部署」：两种后端都必须真正重建会话并保持可用。
    #[test]
    fn test_redeploy_rebuilds_session() {
        let _guard = RIME_TEST_LOCK.lock().unwrap();
        init_test_paths();

        let mut engine = RimeEngine::new();
        assert!(engine.is_ready(), "Rime engine should initialize");
        assert!(engine.redeploy_with_result(), "redeploy should succeed");
        assert!(engine.is_ready(), "engine should be ready after redeploy");
    }

    /// Enter 在「有组合输入 / 无组合输入」下的按下/释放处理结果。
    #[test]
    fn test_enter_key_handling() {
        let _guard = RIME_TEST_LOCK.lock().unwrap();
        init_test_paths();

        let mut engine = RimeEngine::new();
        assert!(engine.is_ready(), "Rime engine should initialize");
        let enter: i32 = 0xFF0D;
        let release: i32 = 0x8000_0000u32 as i32;

        // 1) 无组合输入：直接按回车
        let result = engine.process_key(enter, 0);
        let commit = engine.get_commit();
        println!(
            "[empty] Enter-press: result={}, commit={:?}",
            result, commit
        );
        assert!(!result, "空输入时 Enter 不应被 Rime 拦截");
        assert!(commit.is_none());

        // 2) 输入拼音/编码后按回车（模拟终端里打了字再回车）
        for ch in "ls".chars() {
            engine.process_key(ch as i32, 0);
        }
        let result = engine.process_key(enter, 0);
        let commit = engine.get_commit();
        println!(
            "[composing] Enter-press: result={}, commit={:?}",
            result, commit
        );

        // 3) 同一 Enter 的释放事件
        let result = engine.process_key(enter, release);
        let commit = engine.get_commit();
        println!(
            "[composing] Enter-release: result={}, commit={:?}",
            result, commit
        );

        // 4) 组合已提交后再次回车
        let result = engine.process_key(enter, 0);
        println!("[after-commit] Enter-press: result={}", result);
    }
}
