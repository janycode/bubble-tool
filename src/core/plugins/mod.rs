//! 插件基础设施：manifest/schema、安装注册表、配置凭据、声明式引擎与运行时。
//!
//! 本模块服务 #17（声明式引擎）并为 #18/#19（QuickJS 官方包）与 #20（集市）
//! 提供共享的包/manifest/规则模型。集市、远程安装与 QuickJS 运行不在本模块范围。

pub mod card;
pub mod config;
pub mod engine;
pub mod http;
pub mod install;
pub mod jsonpath;
pub mod manifest;
#[cfg(test)]
mod official_packs;
pub mod probe;
pub mod runtime;
pub mod seed;
pub mod template;

#[cfg(test)]
mod official_weather_tests;

#[cfg(test)]
mod official_nacos_tests;

#[cfg(test)]
mod marketplace_sync_tests;
