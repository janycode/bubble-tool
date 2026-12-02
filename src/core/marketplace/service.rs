//! 集市后台服务：索引拉取、下载与落盘都在独立线程执行，UI 通过事件获取结果。
//!
//! 命令按发送顺序串行处理，因此「准备安装 → 确认/取消」不会并发踩到同一个待确认
//! 安装包；线程 Drop 时发送停止命令并 join。

use std::cmp::Ordering;
use std::thread::{self, JoinHandle};

use crossbeam_channel::{Receiver, Sender};
use tracing::{info, warn};

use super::{
    compare_versions, merge_listings, MarketplaceClient, MarketplaceError, MarketplaceIndex,
    MarketplaceListing, PreparedInstall,
};
use crate::core::plugins::install::PluginStore;

/// UI 发给集市线程的命令。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MarketplaceCommand {
    /// 拉取并验签索引，刷新列表；`auto_update` 时顺带自动更新已安装插件。
    Refresh { auto_update: bool },
    /// 下载并校验指定索引条目，随后发回权限确认数据。
    PrepareInstall(String),
    /// 用户确认后安装已准备的包。
    ConfirmInstall,
    /// 放弃待确认的安装包（清理临时文件）。
    CancelPrepare,
    /// 卸载插件（保留配置与状态）。
    Uninstall(String),
    /// 退出线程。
    Stop,
}

/// 集市线程回传的事件。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MarketplaceEvent {
    /// 索引列表（含与已安装注册表合并后的状态）。
    Listings(Vec<MarketplaceListing>),
    /// 安装包已下载并校验，等待用户确认。
    Prepared(super::InstallPermissionView),
    /// 安装/更新成功。
    Installed { id: String, version: String },
    /// 卸载成功。
    Uninstalled { id: String },
    /// 自动更新因权限变化被跳过，需用户手动确认。
    AutoUpdateSkipped { id: String },
    /// 任一操作失败；界面按 `error.code()` 映射文案。
    Failed(MarketplaceError),
}

/// 集市服务句柄。
pub struct MarketplaceService {
    commands: Sender<MarketplaceCommand>,
    events: Receiver<MarketplaceEvent>,
    join: Option<JoinHandle<()>>,
}

impl MarketplaceService {
    /// 生产入口：默认地址、内置公钥与 ureq 传输。
    pub fn spawn(store: PluginStore) -> Self {
        Self::start(MarketplaceClient::new(store))
    }

    /// 测试入口：注入客户端。
    #[cfg(test)]
    pub fn spawn_with(client: MarketplaceClient) -> Self {
        Self::start(client)
    }

    fn start(client: MarketplaceClient) -> Self {
        let (command_tx, command_rx) = crossbeam_channel::unbounded();
        let (event_tx, event_rx) = crossbeam_channel::unbounded();
        let join = thread::Builder::new()
            .name("marketplace".to_owned())
            .spawn(move || run(client, command_rx, event_tx))
            .ok();
        Self {
            commands: command_tx,
            events: event_rx,
            join,
        }
    }

    /// 刷新集市列表；`auto_update` 时顺带自动更新权限未变的已安装插件。
    pub fn refresh(&self, auto_update: bool) {
        self.send(MarketplaceCommand::Refresh { auto_update });
    }

    pub fn prepare_install(&self, id: &str) {
        self.send(MarketplaceCommand::PrepareInstall(id.to_owned()));
    }

    pub fn confirm_install(&self) {
        self.send(MarketplaceCommand::ConfirmInstall);
    }

    pub fn cancel_prepare(&self) {
        self.send(MarketplaceCommand::CancelPrepare);
    }

    pub fn uninstall(&self, id: &str) {
        self.send(MarketplaceCommand::Uninstall(id.to_owned()));
    }

    /// 取走当前所有事件（UI 每帧调用）。
    pub fn poll_events(&self) -> Vec<MarketplaceEvent> {
        self.events.try_iter().collect()
    }

    /// 等待一个事件；仅测试使用。
    #[cfg(test)]
    pub fn recv_event_timeout(&self, timeout: std::time::Duration) -> Option<MarketplaceEvent> {
        self.events.recv_timeout(timeout).ok()
    }

    fn send(&self, command: MarketplaceCommand) {
        if self.commands.send(command).is_err() {
            warn!("集市线程已退出，命令被丢弃");
        }
    }
}

impl Drop for MarketplaceService {
    fn drop(&mut self) {
        let _ = self.commands.send(MarketplaceCommand::Stop);
        if let Some(join) = self.join.take() {
            let _ = join.join();
        }
    }
}

fn run(
    client: MarketplaceClient,
    commands: Receiver<MarketplaceCommand>,
    events: Sender<MarketplaceEvent>,
) {
    let mut index: Option<MarketplaceIndex> = None;
    let mut pending: Option<PreparedInstall> = None;
    while let Ok(command) = commands.recv() {
        match command {
            MarketplaceCommand::Refresh { auto_update } => match client.fetch_index() {
                Ok(fetched) => {
                    index = Some(fetched);
                    publish_listings(&client, index.as_ref(), &events);
                    if auto_update {
                        auto_update_plugins(&client, index.as_ref(), &events);
                    }
                }
                Err(error) => {
                    warn!(code = error.code(), message = %error, "集市索引加载失败");
                    let _ = events.send(MarketplaceEvent::Failed(error));
                }
            },
            MarketplaceCommand::PrepareInstall(id) => {
                let entry = index.as_ref().and_then(|index| index.entry(&id)).cloned();
                let Some(entry) = entry else {
                    let _ = events.send(MarketplaceEvent::Failed(MarketplaceError::Index(
                        format!("集市列表中没有插件 {id}，请先刷新"),
                    )));
                    continue;
                };
                pending = None;
                match client.prepare_install(&entry) {
                    Ok(prepared) => {
                        let view = prepared.permission_view();
                        pending = Some(prepared);
                        let _ = events.send(MarketplaceEvent::Prepared(view));
                    }
                    Err(error) => {
                        warn!(plugin = %id, code = error.code(), message = %error, "集市安装包准备失败");
                        let _ = events.send(MarketplaceEvent::Failed(error));
                    }
                }
            }
            MarketplaceCommand::ConfirmInstall => match pending.take() {
                Some(prepared) => match client.complete_install(prepared) {
                    Ok(installed) => {
                        info!(plugin = %installed.id, version = %installed.version, "集市插件安装完成");
                        let _ = events.send(MarketplaceEvent::Installed {
                            id: installed.id,
                            version: installed.version,
                        });
                        publish_listings(&client, index.as_ref(), &events);
                    }
                    Err(error) => {
                        warn!(code = error.code(), message = %error, "集市插件安装失败");
                        let _ = events.send(MarketplaceEvent::Failed(error));
                    }
                },
                None => {
                    let _ = events.send(MarketplaceEvent::Failed(MarketplaceError::Install(
                        "没有待确认的安装".to_owned(),
                    )));
                }
            },
            MarketplaceCommand::CancelPrepare => {
                pending = None;
            }
            MarketplaceCommand::Uninstall(id) => match client.uninstall(&id) {
                Ok(()) => {
                    info!(plugin = %id, "集市插件已卸载（配置与状态保留）");
                    let _ = events.send(MarketplaceEvent::Uninstalled { id });
                    publish_listings(&client, index.as_ref(), &events);
                }
                Err(error) => {
                    warn!(plugin = %id, code = error.code(), message = %error, "集市插件卸载失败");
                    let _ = events.send(MarketplaceEvent::Failed(error));
                }
            },
            MarketplaceCommand::Stop => break,
        }
    }
}

fn publish_listings(
    client: &MarketplaceClient,
    index: Option<&MarketplaceIndex>,
    events: &Sender<MarketplaceEvent>,
) {
    let Some(index) = index else {
        return;
    };
    match client.store().load_registry() {
        Ok(registry) => {
            let _ = events.send(MarketplaceEvent::Listings(merge_listings(index, &registry)));
        }
        Err(error) => {
            let _ = events.send(MarketplaceEvent::Failed(MarketplaceError::Registry(
                format!("读取 installed.json 失败：{error}"),
            )));
        }
    }
}

/// 自动更新权限未变化的已安装插件；权限变化时跳过并提醒用户手动确认。
fn auto_update_plugins(
    client: &MarketplaceClient,
    index: Option<&MarketplaceIndex>,
    events: &Sender<MarketplaceEvent>,
) {
    let Some(index) = index else {
        return;
    };
    let registry = match client.store().load_registry() {
        Ok(registry) => registry,
        Err(error) => {
            let _ = events.send(MarketplaceEvent::Failed(MarketplaceError::Registry(
                format!("读取 installed.json 失败：{error}"),
            )));
            return;
        }
    };
    for entry in &index.plugins {
        let Some(installed) = registry.get(&entry.id) else {
            continue;
        };
        if compare_versions(&entry.version, &installed.version) != Some(Ordering::Greater) {
            continue;
        }
        let same_permissions = client
            .store()
            .load_manifest(&entry.id)
            .is_ok_and(|manifest| {
                manifest.kind == entry.kind && manifest.permissions == entry.permissions
            });
        if !same_permissions {
            warn!(plugin = %entry.id, "权限或类型有变化，跳过自动更新");
            let _ = events.send(MarketplaceEvent::AutoUpdateSkipped {
                id: entry.id.clone(),
            });
            continue;
        }
        match client.prepare_install(entry) {
            Ok(prepared) => match client.complete_install(prepared) {
                Ok(installed) => {
                    info!(
                        plugin = %installed.id,
                        version = %installed.version,
                        "集市插件已自动更新"
                    );
                    let _ = events.send(MarketplaceEvent::Installed {
                        id: installed.id,
                        version: installed.version,
                    });
                }
                Err(error) => {
                    warn!(plugin = %entry.id, code = error.code(), message = %error, "集市插件自动更新失败");
                    let _ = events.send(MarketplaceEvent::Failed(error));
                }
            },
            Err(error) => {
                warn!(plugin = %entry.id, code = error.code(), message = %error, "集市自动更新下载失败");
                let _ = events.send(MarketplaceEvent::Failed(error));
            }
        }
    }
    publish_listings(client, index.into(), events);
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use serde_json::json;

    use super::*;
    use crate::core::marketplace::fixtures::{
        client_with, entry_for_zip, entry_value, fake_with_index, package_zip, signing_key,
        temp_package_files, write_market_package_dir, write_package_dir, FakeTransport,
        TEST_INDEX_URL,
    };
    use crate::core::marketplace::InstallState;
    use crate::test_support::TempDir;

    fn recv(service: &MarketplaceService) -> MarketplaceEvent {
        service
            .recv_event_timeout(Duration::from_secs(5))
            .expect("应在超时前收到集市事件")
    }

    #[test]
    fn refresh_publishes_signed_index_listings() {
        let key = signing_key(11);
        let zip = package_zip("demo.refresh", "1.0.0", json!([]));
        let zip_url = "https://market.example/demo.refresh-1.0.0.zip";
        let entry = entry_for_zip("demo.refresh", "1.0.0", zip_url, &zip);
        let fake = fake_with_index(&key, &[entry], vec![(zip_url, zip)]);
        let dir = TempDir::new("market-service-refresh");
        let store = PluginStore::new(dir.path().join("plugins"));
        let service = MarketplaceService::spawn_with(client_with(store, fake, Some(&key)));

        service.refresh(false);
        match recv(&service) {
            MarketplaceEvent::Listings(listings) => {
                assert_eq!(listings.len(), 1);
                assert_eq!(listings[0].entry.id, "demo.refresh");
                assert_eq!(listings[0].state, InstallState::NotInstalled);
            }
            other => panic!("应先收到列表：{other:?}"),
        }
    }

    #[test]
    fn prepare_then_confirm_installs_and_publishes_state() {
        let key = signing_key(11);
        let zip = package_zip(
            "demo.service",
            "1.0.0",
            json!([{"key": "apiKey", "label": "API Key", "type": "password"}]),
        );
        let zip_url = "https://market.example/demo.service-1.0.0.zip";
        let entry = entry_for_zip("demo.service", "1.0.0", zip_url, &zip);
        let fake = fake_with_index(&key, &[entry], vec![(zip_url, zip)]);
        let dir = TempDir::new("market-service-install");
        let store = PluginStore::new(dir.path().join("plugins"));
        let service = MarketplaceService::spawn_with(client_with(store.clone(), fake, Some(&key)));

        service.refresh(false);
        assert!(matches!(recv(&service), MarketplaceEvent::Listings(_)));

        service.prepare_install("demo.service");
        match recv(&service) {
            MarketplaceEvent::Prepared(view) => {
                assert_eq!(view.id, "demo.service");
                assert_eq!(view.password_fields, vec!["API Key"]);
                assert_eq!(view.methods, vec!["GET", "POST"]);
            }
            other => panic!("应收到权限确认数据：{other:?}"),
        }
        assert_eq!(temp_package_files(store.root()).len(), 1);

        service.confirm_install();
        match recv(&service) {
            MarketplaceEvent::Installed { id, version } => {
                assert_eq!(id, "demo.service");
                assert_eq!(version, "1.0.0");
            }
            other => panic!("应先收到安装成功：{other:?}"),
        }
        match recv(&service) {
            MarketplaceEvent::Listings(listings) => {
                assert_eq!(listings[0].state, InstallState::Installed);
            }
            other => panic!("安装后应刷新列表：{other:?}"),
        }
        assert!(store
            .package_dir("demo.service")
            .join("manifest.json")
            .is_file());
        assert_eq!(
            store
                .load_registry()
                .expect("注册表")
                .get("demo.service")
                .expect("注册表项")
                .version,
            "1.0.0"
        );
        assert!(temp_package_files(store.root()).is_empty());
    }

    #[test]
    fn cancel_prepare_discards_pending_package() {
        let key = signing_key(11);
        let zip = package_zip("demo.cancel", "1.0.0", json!([]));
        let zip_url = "https://market.example/demo.cancel-1.0.0.zip";
        let entry = entry_for_zip("demo.cancel", "1.0.0", zip_url, &zip);
        let fake = fake_with_index(&key, &[entry], vec![(zip_url, zip)]);
        let dir = TempDir::new("market-service-cancel");
        let store = PluginStore::new(dir.path().join("plugins"));
        let service = MarketplaceService::spawn_with(client_with(store.clone(), fake, Some(&key)));

        service.refresh(false);
        assert!(matches!(recv(&service), MarketplaceEvent::Listings(_)));
        service.prepare_install("demo.cancel");
        assert!(matches!(recv(&service), MarketplaceEvent::Prepared(_)));

        service.cancel_prepare();
        service.confirm_install();
        match recv(&service) {
            MarketplaceEvent::Failed(error) => assert_eq!(error.code(), "install"),
            other => panic!("取消后确认应失败：{other:?}"),
        }
        assert!(temp_package_files(store.root()).is_empty(), "临时包应清理");
        assert!(store.load_registry().expect("注册表").plugins.is_empty());
    }

    #[test]
    fn uninstall_publishes_listing_and_removes_package() {
        let key = signing_key(11);
        let zip = package_zip("demo.remove", "1.0.0", json!([]));
        let zip_url = "https://market.example/demo.remove-1.0.0.zip";
        let entry = entry_for_zip("demo.remove", "1.0.0", zip_url, &zip);
        let fake = fake_with_index(&key, &[entry], vec![(zip_url, zip)]);
        let dir = TempDir::new("market-service-remove");
        let store = PluginStore::new(dir.path().join("plugins"));
        let service = MarketplaceService::spawn_with(client_with(store.clone(), fake, Some(&key)));

        service.refresh(false);
        assert!(matches!(recv(&service), MarketplaceEvent::Listings(_)));
        service.prepare_install("demo.remove");
        assert!(matches!(recv(&service), MarketplaceEvent::Prepared(_)));
        service.confirm_install();
        assert!(matches!(recv(&service), MarketplaceEvent::Installed { .. }));
        assert!(matches!(recv(&service), MarketplaceEvent::Listings(_)));

        service.uninstall("demo.remove");
        match recv(&service) {
            MarketplaceEvent::Uninstalled { id } => assert_eq!(id, "demo.remove"),
            other => panic!("应先收到卸载成功：{other:?}"),
        }
        match recv(&service) {
            MarketplaceEvent::Listings(listings) => {
                assert_eq!(listings[0].state, InstallState::NotInstalled);
            }
            other => panic!("卸载后应刷新列表：{other:?}"),
        }
        assert!(!store.package_dir("demo.remove").exists());
        assert!(store.load_registry().expect("注册表").plugins.is_empty());
    }

    #[test]
    fn failures_surface_as_failed_events() {
        let key = signing_key(11);
        let offline = FakeTransport::default().with_error(TEST_INDEX_URL, "网络不可达");
        let dir = TempDir::new("market-service-fail");
        let store = PluginStore::new(dir.path().join("plugins"));
        let service =
            MarketplaceService::spawn_with(client_with(store.clone(), offline, Some(&key)));
        service.refresh(false);
        match recv(&service) {
            MarketplaceEvent::Failed(error) => assert_eq!(error.code(), "fetch"),
            other => panic!("离线应报错：{other:?}"),
        }

        // 未刷新时准备安装会被拒绝。
        service.prepare_install("demo.unknown");
        match recv(&service) {
            MarketplaceEvent::Failed(error) => assert_eq!(error.code(), "index"),
            other => panic!("未知条目应报错：{other:?}"),
        }

        // 没有待确认安装时确认会失败。
        service.confirm_install();
        match recv(&service) {
            MarketplaceEvent::Failed(error) => assert_eq!(error.code(), "install"),
            other => panic!("无待确认安装应报错：{other:?}"),
        }

        // 未安装插件卸载会失败。
        service.uninstall("demo.unknown");
        match recv(&service) {
            MarketplaceEvent::Failed(error) => assert_eq!(error.code(), "not_installed"),
            other => panic!("未安装插件卸载应报错：{other:?}"),
        }
    }

    #[test]
    fn prepare_failure_reports_checksum_mismatch() {
        let key = signing_key(11);
        let zip = package_zip("demo.bad", "1.0.0", json!([]));
        let zip_url = "https://market.example/demo.bad-1.0.0.zip";
        let entry = entry_value(
            "demo.bad",
            "1.0.0",
            zip_url,
            &"c".repeat(64),
            zip.len() as u64,
        );
        let fake = fake_with_index(&key, &[entry], vec![(zip_url, zip)]);
        let dir = TempDir::new("market-service-checksum");
        let store = PluginStore::new(dir.path().join("plugins"));
        let service = MarketplaceService::spawn_with(client_with(store, fake, Some(&key)));
        service.refresh(false);
        assert!(matches!(recv(&service), MarketplaceEvent::Listings(_)));
        service.prepare_install("demo.bad");
        match recv(&service) {
            MarketplaceEvent::Failed(error) => assert_eq!(error.code(), "checksum"),
            other => panic!("坏校验和应报错：{other:?}"),
        }
    }

    #[test]
    fn auto_update_installs_newer_version_when_permissions_unchanged() {
        let key = signing_key(11);
        let zip = package_zip("demo.auto", "2.0.0", json!([]));
        let zip_url = "https://market.example/demo.auto-2.0.0.zip";
        let entry = entry_for_zip("demo.auto", "2.0.0", zip_url, &zip);
        let fake = fake_with_index(&key, &[entry], vec![(zip_url, zip)]);
        let dir = TempDir::new("market-service-auto");
        let store = PluginStore::new(dir.path().join("plugins"));
        let source = dir.path().join("source");
        write_market_package_dir(&source, "demo.auto", "1.0.0");
        store.install_from_dir(&source).expect("安装旧版");
        let service = MarketplaceService::spawn_with(client_with(store.clone(), fake, Some(&key)));

        service.refresh(true);
        match recv(&service) {
            MarketplaceEvent::Listings(listings) => {
                assert_eq!(
                    listings[0].state,
                    InstallState::UpdateAvailable {
                        installed_version: "1.0.0".to_owned()
                    }
                );
            }
            other => panic!("应先收到列表：{other:?}"),
        }
        match recv(&service) {
            MarketplaceEvent::Installed { id, version } => {
                assert_eq!(id, "demo.auto");
                assert_eq!(version, "2.0.0");
            }
            other => panic!("自动更新应直接安装：{other:?}"),
        }
        match recv(&service) {
            MarketplaceEvent::Listings(listings) => {
                assert_eq!(listings[0].state, InstallState::Installed);
            }
            other => panic!("自动更新后应刷新列表：{other:?}"),
        }
        assert_eq!(
            store
                .load_registry()
                .expect("注册表")
                .get("demo.auto")
                .expect("注册表项")
                .version,
            "2.0.0"
        );
    }

    #[test]
    fn auto_update_skips_plugins_whose_permissions_changed() {
        let key = signing_key(11);
        let zip = package_zip("demo.perm", "2.0.0", json!([]));
        let zip_url = "https://market.example/demo.perm-2.0.0.zip";
        let entry = entry_for_zip("demo.perm", "2.0.0", zip_url, &zip);
        let fake = fake_with_index(&key, &[entry], vec![(zip_url, zip)]);
        let dir = TempDir::new("market-service-perm");
        let store = PluginStore::new(dir.path().join("plugins"));
        let source = dir.path().join("source");
        write_package_dir(&source, "demo.perm", "1.0.0");
        store.install_from_dir(&source).expect("安装旧版");
        let service = MarketplaceService::spawn_with(client_with(store.clone(), fake, Some(&key)));

        service.refresh(true);
        assert!(matches!(recv(&service), MarketplaceEvent::Listings(_)));
        match recv(&service) {
            MarketplaceEvent::AutoUpdateSkipped { id } => assert_eq!(id, "demo.perm"),
            other => panic!("权限变化应跳过自动更新：{other:?}"),
        }
        match recv(&service) {
            MarketplaceEvent::Listings(listings) => {
                assert_eq!(
                    listings[0].state,
                    InstallState::UpdateAvailable {
                        installed_version: "1.0.0".to_owned()
                    }
                );
            }
            other => panic!("跳过自动更新后应刷新列表：{other:?}"),
        }
        assert_eq!(
            store
                .load_registry()
                .expect("注册表")
                .get("demo.perm")
                .expect("注册表项")
                .version,
            "1.0.0",
            "权限变化时不应自动更新"
        );
    }
}
