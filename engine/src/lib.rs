//! Release Lab — движок записи и воспроизведения веб-настройки.
//!
//! Паритет с прототипом release-lab-app: запись → семантические шаги → параметр →
//! воспроизведение на другой странице/ВМ. Транспорт — CDP, без Playwright,
//! Docker, X11 и VNC. Кадры скринкаста — байтами JPEG.

pub mod browser;
pub mod cdp;
pub mod model;
pub mod replay;
pub mod session;

pub use browser::{Browser, Page};
pub use cdp::{Cdp, CdpError, CdpEvent};
pub use model::{
    collect, param_key, validate_steps, value_for, ActionType, Locator, LocatorValue, Param,
    RecordedAction, RoleName, Step,
};
pub use replay::{
    execute_steps, execute_steps_with, execute_steps_cancellable, ReplayOutcome, StepCb, StepResult, StepStatus,
};
pub use session::{KeyInput, MouseInput, Session, SessionEvent, SessionOptions};

/// Исходник инжектируемого рекордера (для /recorder/source).
pub fn recorder_source() -> &'static str {
    include_str!("../js/recorder.js")
}
