//! Experimental isolated integration with a real, explicitly allowlisted Proxmox VM.
use std::process::Stdio;
use axum::{extract::Extension, http::StatusCode, response::{IntoResponse,Response}, Json};
use serde_json::{json,Value};
use tokio::{io::AsyncWriteExt, process::Command, sync::Mutex};
use crate::auth::Session;
static RUN_LOCK: Mutex<()> = Mutex::const_new(());
fn response(code: StatusCode, data: Value)->Response {(code,Json(data)).into_response()}
fn err(code:StatusCode,text:&str)->Response {response(code,json!({"error":text}))}
fn authorized(s:&Session)->bool {
    std::env::var("RL_PVE_OPERATOR").ok().is_some_and(|name| !name.is_empty() && name==s.name)
}
pub async fn inventory(Extension(s):Extension<Session>)->Response {
    if !authorized(&s) {return err(StatusCode::FORBIDDEN,"Лаборатория доступна только локально назначенному оператору (RL_PVE_OPERATOR)")}
    invoke(json!({"action":"inventory"})).await
}
pub async fn experiment(Extension(s):Extension<Session>,Json(b):Json<Value>)->Response {
    if !authorized(&s) {return err(StatusCode::FORBIDDEN,"Недостаточно прав")}
    if !matches!(b["action"].as_str(),Some("capture"|"replay")) {return err(StatusCode::BAD_REQUEST,"Неизвестный эксперимент")}
    invoke(b).await
}
async fn invoke(b:Value)->Response {
    let Ok(_lock)=RUN_LOCK.try_lock() else {return err(StatusCode::CONFLICT,"Другой эксперимент выполняется")};
    let tool=std::env::var("RL_PVE_TOOL").unwrap_or_else(|_|"platform/tools/pve_lab.py".into());
    let python=std::env::var("RL_PVE_PYTHON").unwrap_or_else(|_|"/usr/bin/python3".into());
    let mut cmd=Command::new(python);
    cmd.arg(tool).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).kill_on_drop(true);
    let mut process=match cmd.spawn(){Ok(p)=>p,Err(_)=>return err(StatusCode::SERVICE_UNAVAILABLE,"Не удалось запустить локальный помощник Proxmox")};
    if let Some(mut stdin)=process.stdin.take(){
        if stdin.write_all(b.to_string().as_bytes()).await.is_err(){return err(StatusCode::BAD_GATEWAY,"Помощник не принимает запрос")}
    }
    let output=match tokio::time::timeout(std::time::Duration::from_secs(300),process.wait_with_output()).await{
        Ok(Ok(out))=>out,_=>return err(StatusCode::GATEWAY_TIMEOUT,"Не получен ответ помощника")
    };
    if !output.status.success(){return err(StatusCode::BAD_GATEWAY,"Помощник завершился с ошибкой")}
    match serde_json::from_slice::<Value>(&output.stdout){
        Ok(v) if v.get("error").is_some()=>response(StatusCode::BAD_GATEWAY,v),
        Ok(v)=>response(StatusCode::OK,v),
        Err(_)=>err(StatusCode::BAD_GATEWAY,"Некорректный ответ помощника")
    }
}
