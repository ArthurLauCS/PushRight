//! AI 审查：三种审查范围的改动和按区块的指纹（scope）、审查后端 agy / HTTP（backend）、提示词和回复解析（prompt）、
//! 块级缓存 / 文件概览 / 文件记忆 / 规范摘要 / 审查历史（store）、给外部 AI 读的复核文件（export）、全量分析跳过哪些文件（ignore）。
//! 逐块评注之上有两层：每个文件一两句的全文修改概览，和整个范围的全局深度审查（`GlobalReview`）。界面在 app 的 ai_review.rs。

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

/// 旧格式的全局要点（一条风险指向一个块）：全局深度审查之前的全量历史里留着，只读不写
#[derive(Serialize, Deserialize, Clone, PartialEq, Debug, Default)]
#[serde(default)]
pub struct TopItem {
    pub path: String,
    pub fingerprint: String,
    pub level: Risk,
    pub text: String,
}

/// 全局深度审查的五个维度
#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug, Default)]
#[serde(rename_all = "lowercase")]
pub enum Dimension {
    /// 跨文件逻辑与数据流
    #[default]
    Flow,
    /// 接口、契约与持久化兼容
    Contract,
    /// 异常、边界与并发安全
    Safety,
    /// 架构职责与仓库规范
    Architecture,
    /// 测试与验证缺口
    Tests,
}

impl Dimension {
    pub const ALL: [Dimension; 5] = [Dimension::Flow, Dimension::Contract, Dimension::Safety, Dimension::Architecture, Dimension::Tests];

    /// 模型可能回中文名或序号；认不出的算跨文件逻辑
    pub fn parse(s: &str) -> Dimension {
        let s = s.trim().to_lowercase();
        Dimension::ALL.into_iter().find(|d| s == d.key() || s.contains(d.key()) || s.contains(d.zh()) || s == (d.index() + 1).to_string()).unwrap_or_default()
    }

    pub fn key(self) -> &'static str {
        match self {
            Dimension::Flow => "flow",
            Dimension::Contract => "contract",
            Dimension::Safety => "safety",
            Dimension::Architecture => "architecture",
            Dimension::Tests => "tests",
        }
    }

    /// 认中文回复用的关键词
    fn zh(self) -> &'static str {
        match self {
            Dimension::Flow => "数据流",
            Dimension::Contract => "契约",
            Dimension::Safety => "边界",
            Dimension::Architecture => "架构",
            Dimension::Tests => "测试",
        }
    }

    /// 在 `ALL` 和按维度排的文案数组里的下标
    pub fn index(self) -> usize {
        self as usize
    }
}

/// 发现指向的改动块
#[derive(Serialize, Deserialize, Clone, PartialEq, Debug, Default)]
#[serde(default)]
pub struct Place {
    pub path: String,
    pub fingerprint: String,
}

/// 全局深度审查的一条跨文件发现
#[derive(Serialize, Deserialize, Clone, PartialEq, Debug, Default)]
#[serde(default)]
pub struct Finding {
    pub level: Risk,
    pub dimension: Dimension,
    pub title: String,
    /// 跨文件的运行时影响
    pub impact: String,
    /// 建议处理
    pub advice: String,
    /// 涉及的改动块；模型回的块号都对不上时为空，发现照样留着
    pub places: Vec<Place>,
}

/// 全局深度审查：整个范围（被忽略的文件除外）跨文件看一遍的结论和发现。文字里可能有反引号代码和 `**重点**`
#[derive(Serialize, Deserialize, Clone, PartialEq, Debug, Default)]
#[serde(default)]
pub struct GlobalReview {
    /// 一句话的提交建议
    pub verdict: String,
    /// 2–3 句跨文件的整体概括
    pub overview: String,
    pub findings: Vec<Finding>,
}

impl GlobalReview {
    /// 整体等级：最重的发现；没有发现时为 None
    pub fn level(&self) -> Option<Risk> {
        self.findings.iter().map(|f| f.level).min()
    }

    /// 四档风险、五个维度各有几条发现
    pub fn counts(&self) -> ([usize; 4], [usize; 5]) {
        let (mut risks, mut dims) = ([0; 4], [0; 5]);
        for f in &self.findings {
            risks[f.level.index()] += 1;
            dims[f.dimension.index()] += 1;
        }
        (risks, dims)
    }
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

    #[test]
    fn dimension_aliases_and_review_counts() {
        assert_eq!(Dimension::parse("Tests"), Dimension::Tests);
        assert_eq!(Dimension::parse("接口、契约与持久化兼容"), Dimension::Contract);
        assert_eq!(Dimension::parse("3"), Dimension::Safety);
        assert_eq!(Dimension::parse("architecture & conventions"), Dimension::Architecture);
        assert_eq!(Dimension::parse("??"), Dimension::Flow);
        let f = |level, dimension| Finding { level, dimension, ..Default::default() };
        let r = GlobalReview { findings: vec![f(Risk::Contract, Dimension::Contract), f(Risk::High, Dimension::Flow), f(Risk::Low, Dimension::Contract)], ..Default::default() };
        assert_eq!(r.level(), Some(Risk::High));
        assert_eq!(r.counts(), ([1, 0, 1, 1], [1, 2, 0, 0, 0]));
        assert_eq!(GlobalReview::default().level(), None);
    }
}
