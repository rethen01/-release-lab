//! Модель данных рекордера: локаторы, действия, шаги, параметры.
//! Формат совпадает с прототипом (release-lab-app): те же стратегии локаторов,
//! те же правила выноса значений в параметры и обработки секретов.

use serde::{Deserialize, Serialize};
use std::collections::HashMap;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoleName {
    pub role: String,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum LocatorValue {
    Text(String),
    Role(RoleName),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Locator {
    pub strategy: String,
    pub value: LocatorValue,
}

impl Locator {
    pub fn testid(v: &str) -> Self {
        Self {
            strategy: "testid".into(),
            value: LocatorValue::Text(v.into()),
        }
    }
    pub fn css(v: &str) -> Self {
        Self {
            strategy: "css".into(),
            value: LocatorValue::Text(v.into()),
        }
    }
    pub fn text(&self) -> Option<&str> {
        match &self.value {
            LocatorValue::Text(s) => Some(s),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ActionType {
    Fill,
    Click,
    Check,
    Uncheck,
    Select,
    Press,
}

/// Действие, пришедшее из страницы через CDP-биндинг. id/ts проставляет сессия.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RecordedAction {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub ts: u64,
    #[serde(rename = "type")]
    pub kind: ActionType,
    pub locator: Locator,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub secret: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
    /// Отметка «параметр» из интерфейса; секреты параметризуются автоматически.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub param: Option<String>,
}

/// Шаг сценария: значение либо параметр, никогда оба сразу.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Step {
    #[serde(rename = "type")]
    pub kind: ActionType,
    pub locator: Locator,
    pub title: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub param: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub value: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Param {
    pub key: String,
    pub label: String,
    pub example: String,
    pub secret: bool,
}

/// Ключ параметра по локатору — как paramKey в интерфейсе прототипа.
pub fn param_key(locator: &Locator, action_id: &str) -> String {
    match locator.text() {
        Some(v) if locator.strategy == "testid" => v.replace('-', "_"),
        Some(v) if locator.strategy == "css" && v.starts_with('#') => v[1..].replace('-', "_"),
        _ => format!("param_{}", action_id),
    }
}

/// Сборка шагов и параметров из записанных действий (collect в интерфейсе прототипа).
pub fn collect(actions: &[RecordedAction]) -> (Vec<Step>, Vec<Param>) {
    let mut steps = Vec::new();
    let mut params = Vec::new();
    for a in actions {
        let mut s = Step {
            kind: a.kind,
            locator: a.locator.clone(),
            title: a.title.clone(),
            key: a.key.clone(),
            param: None,
            value: None,
        };
        if matches!(a.kind, ActionType::Fill | ActionType::Select) {
            if a.secret || a.param.is_some() {
                let key = a
                    .param
                    .clone()
                    .unwrap_or_else(|| param_key(&a.locator, &a.id))
                    .trim()
                    .to_string();
                s.param = Some(key.clone());
                let t = a.title.as_str();
                let t = t.strip_prefix("Заполнить «").unwrap_or(t);
                let t = t.strip_suffix('»').unwrap_or(t);
                params.push(Param {
                    key,
                    label: t.to_string(),
                    example: if a.secret {
                        String::new()
                    } else {
                        a.value.clone().unwrap_or_default()
                    },
                    secret: a.secret,
                });
            } else {
                s.value = a.value.clone();
            }
        }
        steps.push(s);
    }
    (steps, params)
}

/// Значение шага при воспроизведении: параметр подставляется, сохранённый шаг не меняется.
pub fn value_for(step: &Step, values: &HashMap<String, String>) -> String {
    match &step.param {
        Some(p) => values.get(p).cloned().unwrap_or_default(),
        None => step.value.clone().unwrap_or_default(),
    }
}

pub fn validate_steps(steps: &[Step]) -> Result<(), String> {
    for (i, s) in steps.iter().enumerate() {
        let n = i + 1;
        if !matches!(
            s.locator.strategy.as_str(),
            "testid" | "label" | "id" | "name" | "placeholder" | "role" | "css"
        ) {
            return Err(format!(
                "шаг {n}: неизвестная стратегия локатора «{}»",
                s.locator.strategy
            ));
        }
        let is_role = matches!(s.locator.value, LocatorValue::Role(_));
        if (s.locator.strategy == "role") != is_role {
            return Err(format!(
                "шаг {n}: значение локатора не соответствует стратегии «{}»",
                s.locator.strategy
            ));
        }
        if matches!(s.kind, ActionType::Fill | ActionType::Select) {
            let has_param = s
                .param
                .as_deref()
                .map(|p| !p.trim().is_empty())
                .unwrap_or(false);
            if has_param && s.value.is_some() { return Err(format!("шаг {n}: значение и параметр взаимоисключающие")); }
            if !has_param && s.value.is_none() {
                return Err(format!(
                    "шаг {n}: у fill/select должно быть значение или непустой параметр"
                ));
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fill(id: &str, loc: Locator, value: &str, secret: bool) -> RecordedAction {
        RecordedAction {
            id: id.into(),
            ts: 0,
            kind: ActionType::Fill,
            locator: loc,
            title: "Заполнить «Поле»".into(),
            value: Some(value.into()),
            secret,
            key: None,
            param: None,
        }
    }

    #[test]
    fn param_key_testid_snake() {
        assert_eq!(
            param_key(&Locator::testid("domain-controller"), "a1"),
            "domain_controller"
        );
    }

    #[test]
    fn param_key_css_id() {
        assert_eq!(
            param_key(&Locator::css("#management-server"), "a1"),
            "management_server"
        );
    }

    #[test]
    fn param_key_fallback() {
        let loc = Locator {
            strategy: "label".into(),
            value: LocatorValue::Text("Домен".into()),
        };
        assert_eq!(param_key(&loc, "a7"), "param_a7");
    }

    #[test]
    fn secret_becomes_param_without_example() {
        let a = fill("a1", Locator::testid("admin-password"), "", true);
        let (steps, params) = collect(&[a]);
        assert_eq!(steps[0].param.as_deref(), Some("admin_password"));
        assert!(steps[0].value.is_none());
        assert_eq!(params[0].example, "");
        assert!(params[0].secret);
    }

    #[test]
    fn password_value_never_in_steps() {
        let mut a = fill("a1", Locator::testid("admin-password"), "s3cret", true);
        a.value = Some("s3cret".into());
        let (steps, _) = collect(&[a]);
        assert!(steps[0].value.is_none());
        assert_eq!(steps[0].param.as_deref(), Some("admin_password"));
    }

    #[test]
    fn plain_fill_keeps_value() {
        let a = fill("a1", Locator::testid("hostname"), "collector-01", false);
        let (steps, params) = collect(&[a]);
        assert_eq!(steps[0].value.as_deref(), Some("collector-01"));
        assert!(steps[0].param.is_none());
        assert!(params.is_empty());
    }

    #[test]
    fn marked_fill_becomes_param_with_example() {
        let mut a = fill("a1", Locator::testid("hostname"), "collector-01", false);
        a.param = Some("hostname".into());
        let (steps, params) = collect(&[a]);
        assert_eq!(steps[0].param.as_deref(), Some("hostname"));
        assert!(steps[0].value.is_none());
        assert_eq!(params[0].example, "collector-01");
        assert_eq!(params[0].label, "Поле");
    }

    #[test]
    fn value_for_substitutes_param() {
        let mut s = Step {
            kind: ActionType::Fill,
            locator: Locator::testid("hostname"),
            title: "t".into(),
            key: None,
            param: Some("hostname".into()),
            value: None,
        };
        let mut values = HashMap::new();
        values.insert("hostname".to_string(), "collector-02".to_string());
        assert_eq!(value_for(&s, &values), "collector-02");
        assert_eq!(value_for(&s, &HashMap::new()), "");
        s.param = None;
        s.value = Some("default".into());
        assert_eq!(value_for(&s, &values), "default");
    }

    #[test]
    fn validate_rejects_bad_strategy_and_empty_param() {
        let mut s = Step {
            kind: ActionType::Fill,
            locator: Locator::testid("x"),
            title: "t".into(),
            key: None,
            param: Some("  ".into()),
            value: None,
        };
        assert!(validate_steps(&[s.clone()]).is_err());
        s.param = None;
        s.value = Some("v".into());
        assert!(validate_steps(&[s.clone()]).is_ok());
        s.locator.strategy = "xpath".into();
        assert!(validate_steps(&[s]).is_err());
    }
}
