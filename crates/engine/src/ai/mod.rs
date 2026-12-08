//! AI 审查：三种审查范围的改动和按区块的指纹（scope）、审查后端 agy / HTTP（backend）、提示词和回复解析（prompt）、
//! 块级缓存 / 文件记忆 / 规范摘要 / 审查历史（store）、给外部 AI 读的复核文件（export）、全量分析跳过哪些文件（ignore）。界面在 app 的 ai_review.rs。

pub mod backend;
pub mod export;
pub mod ignore;
pub mod prompt;
pub mod scope;
pub mod store;

use serde::{Deserialize, Serialize};

/// 风险等级，从重到轻排；`min()` 取到的就是最重的那个
#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug, Default)]
#[serde(rename_all = "lowercase")]
pub enum Risk {
    High,
    Medium,
    /// 需留意契约：调用方、配置表、接口或数据格式要跟着改
    Contract,
    #[default]
    Low,
}

impl Risk {
    pub const ALL: [Risk; 4] = [Risk::High, Risk::Medium, Risk::Contract, Risk::Low];

    /// 模型可能用中文或别的写法回等级；认不出的算低风险
    pub fn parse(s: &str) -> Risk {
        match s.trim().to_lowercase().as_str() {
            "high" | "critical" | "高" | "高风险" => Risk::High,
            "medium" | "med" | "中" | "中风险" => Risk::Medium,
            "contract" | "契约" | "需留意契约" => Risk::Contract,
            _ => Risk::Low,
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            Risk::High => "high",
            Risk::Medium => "medium",
            Risk::Contract => "contract",
            Risk::Low => "low",
        }
    }

    /// 在 `ALL` 和按等级排的文案数组里的下标
    pub fn index(self) -> usize {
        self as usize
    }
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Debug, Default)]
pub struct RiskItem {
    pub level: Risk,
    pub text: String,
}

/// 一个改动块里的一处细节，小到一行格式调整也单列
#[derive(Serialize, Deserialize, Clone, PartialEq, Debug, Default)]
#[serde(default)]
pub struct Detail {
    /// 位置：`文件:行` 或函数名
    #[serde(rename = "where")]
    pub at: String,
    pub what: String,
    pub reason: String,
    /// 依据：规则文件、格式化配置、语言惯例、按需求改……
    pub source: String,
}

/// 一个改动块的四段式评注
#[derive(Serialize, Deserialize, Clone, PartialEq, Debug, Default)]
#[serde(default)]
pub struct Analysis {
    pub title: String,
    /// 「改之前」是从代码推断的（code）还是取自开发者填的背景（background）
    pub basis: String,
    /// 改之前为什么这么写
    pub before: String,
    /// 为什么改、前后区别
    pub why: Vec<String>,
    /// 逐点拆解
    pub details: Vec<Detail>,
    /// 可能产生的新 Bug / 边界
    pub risks: Vec<RiskItem>,
}

impl Analysis {
    /// 最重的风险；没有风险时为 None
    pub fn risk(&self) -> Option<Risk> {
        self.risks.iter().map(|r| r.level).min()
    }
}

/// 上次指出的风险这次修了没有（文件有记忆时模型给出）
#[derive(Serialize, Deserialize, Clone, PartialEq, Debug, Default)]
#[serde(default)]
pub struct Followup {
    pub risk: String,
    pub fixed: bool,
    pub note: String,
}

/// 全局最值得关注的要点：指向某个文件的某个块
#[derive(Serialize, Deserialize, Clone, PartialEq, Debug, Default)]
#[serde(default)]
pub struct TopItem {
    pub path: String,
    pub fingerprint: String,
    pub level: Risk,
    pub text: String,
}

/// 内容的 SHA-1（十六进制），块指纹和规范文件的哈希用
pub fn sha1(bytes: &[u8]) -> String {
    let mut h = gix::hash::hasher(gix::hash::Kind::Sha1);
    h.update(bytes);
    h.try_finalize().map(|id| id.to_string()).unwrap_or_default()
}

/// 现在的 Unix 秒
pub fn now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn risk_order_and_aliases() {
        assert_eq!(Risk::parse("需留意契约"), Risk::Contract);
        assert_eq!(Risk::parse(" HIGH "), Risk::High);
        assert_eq!(Risk::parse("whatever"), Risk::Low);
        let a = Analysis { risks: vec![RiskItem { level: Risk::Low, text: "a".into() }, RiskItem { level: Risk::Medium, text: "b".into() }], ..Default::default() };
        assert_eq!(a.risk(), Some(Risk::Medium));
        assert_eq!(Analysis::default().risk(), None);
    }
}
