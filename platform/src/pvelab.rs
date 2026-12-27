//! Experimental integration. Settings are private to the authenticated editor/owner.
//! Secret files are outside SQLite and event streams, chmod 0600 under a 0700 directory.
use std::{fs, io::{Read, Write}, path::{Path, PathBuf}, process::Stdio};
use axum::{extract::{Extension, State}, http::{header, StatusCode, Uri}, response::{IntoResponse,Response}, Json};
use serde_json::{json,Value};
use tokio::{io::AsyncWriteExt, process::Command, sync::Mutex};
use crate::{auth::{self, Session}, AppState};
static RUN_LOCK: Mutex<()> = Mutex::const_new(());
const MAX_CONFIG: u64 = 128 * 1024;

fn response(code: StatusCode, data: Value)->Response {
    (code, [(header::CACHE_CONTROL, "no-store")], Json(data)).into_response()
}
fn err(code:StatusCode,text:&str)->Response {response(code,json!({"error":text}))}
async fn authorized(st: &AppState, s:&Session)->bool {
    st.store.list("workspaces", &[]).await.iter()
        .any(|w| auth::can_edit(auth::role_in(w, &s.name).as_deref()))
}
fn denied()->Response {err(StatusCode::FORBIDDEN,"Лаборатория доступна владельцам и редакторам пространств")}
fn io_err()->Response {err(StatusCode::INTERNAL_SERVER_ERROR,"Не удалось прочитать или сохранить приватную конфигурацию Proxmox")}
fn not_configured()->Response {err(StatusCode::BAD_REQUEST,"Сначала сохраните параметры подключения Proxmox в лаборатории ОС")}
fn user_config_path(st:&AppState,s:&Session)->Option<PathBuf> {
    let id = &s.user_id;
    if id.is_empty() || id.len()>128 || !id.bytes().all(|c| c.is_ascii_alphanumeric() || c==b'_' || c==b'-') {return None}
    Some(st.store.pve_dir().join(format!("{id}.json")))
}
#[cfg(unix)]
fn restricted(meta:&fs::Metadata, directory: bool)->bool {
    use std::os::unix::fs::PermissionsExt;
    !meta.file_type().is_symlink() && (if directory {meta.is_dir()} else {meta.is_file()}) && meta.permissions().mode() & 0o077 == 0
}
#[cfg(not(unix))]
fn restricted(_meta:&fs::Metadata,_directory:bool)->bool {false}

fn read_config(path:&Path)->Result<Option<Value>,()> {
    let parent=path.parent().ok_or(())?;
    match fs::symlink_metadata(parent) {
        Ok(m) if restricted(&m,true)=>{},
        Err(e) if e.kind()==std::io::ErrorKind::NotFound=>return Ok(None),
        _=>return Err(()),
    }
    let meta=match fs::symlink_metadata(path) {
        Ok(m)=>m,
        Err(e) if e.kind()==std::io::ErrorKind::NotFound=>return Ok(None),
        _=>return Err(()),
    };
    if !restricted(&meta,false) || meta.len()>MAX_CONFIG {return Err(())}
    let mut raw=Vec::new();
    fs::File::open(path).map_err(|_|())?.take(MAX_CONFIG+1).read_to_end(&mut raw).map_err(|_|())?;
    if raw.len() as u64>MAX_CONFIG {return Err(())}
    let v:Value=serde_json::from_slice(&raw).map_err(|_|())?;
    if !v.is_object() || v["token"].as_str().is_none() {return Err(())}
    Ok(Some(v))
}
#[cfg(unix)]
fn write_config(path:&Path,c:&Value)->Result<(),()> {
    use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
    let parent=path.parent().ok_or(())?;
    match fs::DirBuilder::new().mode(0o700).create(parent) {
        Ok(())=>{},
        Err(e) if e.kind()==std::io::ErrorKind::AlreadyExists=>{},
        Err(_)=>return Err(()),
    }
    if !restricted(&fs::symlink_metadata(parent).map_err(|_|())?,true) {return Err(())}
    let bytes=serde_json::to_vec(c).map_err(|_|())?;
    if bytes.len() as u64>MAX_CONFIG {return Err(())}
    let tmp=parent.join(format!(".{}-{}.tmp",path.file_name().and_then(|v|v.to_str()).ok_or(())?,crate::util::rand_token(12)));
    let mut file=fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&tmp).map_err(|_|())?;
    let result=(|| {
        file.write_all(&bytes).map_err(|_|())?;
        file.sync_all().map_err(|_|())?;
        drop(file);
        fs::rename(&tmp,path).map_err(|_|())?;
        Ok(())
    })();
    if result.is_err() {let _=fs::remove_file(&tmp);}
    result
}
#[cfg(not(unix))]
fn write_config(_path:&Path,_c:&Value)->Result<(),()> {Err(())}

fn summary(c:Option<&Value>)->Value {
    if let Some(c)=c {
        let id=c["token"].as_str().and_then(|t|t.split_once('=')).map(|(id,_)|id).unwrap_or("");
        json!({"configured":true,"url":c["url"],"tokenId":id,"vmids":c["vmids"],"tlsMode":c["tls_mode"],"hasCa":c["ca_pem"].as_str().is_some_and(|s|!s.is_empty())})
    } else {
        json!({"configured":false,"url":"","tokenId":"","vmids":[],"tlsMode":"system","hasCa":false})
    }
}
fn valid_component(s:&str)->bool {
    !s.is_empty() && s.len()<=128 && s.bytes().all(|c|c.is_ascii_alphanumeric() || matches!(c,b'.'|b'_'|b'-'))
}
fn valid_token_id(id:&str)->bool {
    let Some((user,token))=id.split_once('!') else {return false};
    let Some((name,realm))=user.split_once('@') else {return false};
    valid_component(name)&&valid_component(realm)&&valid_component(token)
}
fn parse_config(b:&Value,old:Option<&Value>)->Result<Value,&'static str> {
    let o=b.as_object().ok_or("Неверная форма подключения")?;
    if o.keys().any(|k|!matches!(k.as_str(),"url"|"tokenId"|"tokenSecret"|"vmids"|"tlsMode"|"caPem"|"confirmInsecure")) {return Err("Неизвестный параметр подключения")}
    let url=b["url"].as_str().ok_or("Укажите URL Proxmox")?.trim().trim_end_matches('/');
    let uri:Uri=url.parse().map_err(|_|"Укажите HTTPS URL Proxmox с портом, без пути")?;
    if url.len()>512 || uri.scheme_str()!=Some("https") || !uri.authority().is_some_and(|a| !a.as_str().contains('@') && a.port_u16().is_some()) || uri.path()!="/" || uri.query().is_some() || !url.starts_with("https://") {return Err("Укажите HTTPS URL Proxmox с портом, без пути")}
    let token_id=b["tokenId"].as_str().ok_or("Укажите ID API-токена")?.trim();
    if !valid_token_id(token_id) {return Err("ID токена должен иметь вид пользователь@realm!token")}
    let mut vmids=Vec::new();
    let vals=b["vmids"].as_array().ok_or("Укажите разрешённые VMID")?;
    if vals.is_empty() || vals.len()>64 {return Err("Укажите от 1 до 64 разрешённых VMID")}
    for v in vals {
        let id=v.as_u64().filter(|v| (100..=999999999).contains(v)).ok_or("VMID должен быть целым числом от 100 до 999999999")?;
        if !vmids.contains(&id) {vmids.push(id);}
    }
    let mode=b["tlsMode"].as_str().ok_or("Выберите режим TLS")?;
    if !matches!(mode,"system"|"custom"|"insecure") {return Err("Неверный режим TLS")}
    if mode=="insecure" && b["confirmInsecure"].as_bool()!=Some(true) {return Err("Подтвердите риск подключения без проверки сертификата")}
    let old_mode=old.and_then(|v|v["tls_mode"].as_str()).unwrap_or("system");
    let old_ca=old.and_then(|v|v["ca_pem"].as_str()).unwrap_or("");
    let ca=if mode=="custom" {
        let pem=b["caPem"].as_str().unwrap_or("").trim();
        if pem.is_empty() && old_mode=="custom" && old.is_some_and(|v|v["url"]==url) && !old_ca.is_empty() {old_ca}
        else {pem}
    } else {""};
    if mode=="custom" && (ca.len()>64*1024 || !ca.starts_with("-----BEGIN CERTIFICATE-----") || !ca.ends_with("-----END CERTIFICATE-----") || ca.contains("PRIVATE KEY")) {
        return Err("Вставьте публичный CA-сертификат в PEM (без закрытого ключа)")
    }
    let secret=b["tokenSecret"].as_str().unwrap_or("");
    let token=if secret.is_empty() {
        let old=old.ok_or("Введите секрет API-токена")?;
        if old["url"]!=url || old_mode!=mode || ca!=old_ca {return Err("При изменении URL или TLS требуется снова указать секрет API-токена")}
        let previous=old["token"].as_str().ok_or("Введите секрет API-токена")?;
        if previous.split_once('=').map(|x|x.0)!=Some(token_id) {return Err("При смене ID токена требуется новый секрет")}
        previous.to_owned()
    } else {
        if !valid_component(secret) {return Err("Неверный формат секрета API-токена")}
        format!("{token_id}={secret}")
    };
    Ok(json!({"url":url,"token":token,"vmids":vmids,"tls_mode":mode,"ca_pem":ca}))
}

pub async fn settings(State(st):State<AppState>,Extension(s):Extension<Session>)->Response {
    if !authorized(&st,&s).await {return denied()}
    let Some(path)=user_config_path(&st,&s) else {return io_err()};
    match read_config(&path) {
        Ok(c)=>response(StatusCode::OK,summary(c.as_ref())),
        Err(())=>io_err(),
    }
}
pub async fn save_settings(State(st):State<AppState>,Extension(s):Extension<Session>,Json(b):Json<Value>)->Response {
    if !authorized(&st,&s).await {return denied()}
    let Ok(_lock)=RUN_LOCK.try_lock() else {return err(StatusCode::CONFLICT,"Другой эксперимент выполняется")};
    let Some(path)=user_config_path(&st,&s) else {return io_err()};
    let Ok(old)=read_config(&path) else {return io_err()};
    let c=match parse_config(&b,old.as_ref()) {
        Ok(c)=>c,
        Err(e)=>return err(StatusCode::BAD_REQUEST,e),
    };
    if write_config(&path,&c).is_err(){return io_err()}
    response(StatusCode::OK,summary(Some(&c)))
}
pub async fn inventory(State(st):State<AppState>,Extension(s):Extension<Session>)->Response {
    if !authorized(&st,&s).await {return denied()}
    invoke_for_user(&st,&s,json!({"action":"inventory"})).await
}
pub async fn experiment(State(st):State<AppState>,Extension(s):Extension<Session>,Json(b):Json<Value>)->Response {
    if !authorized(&st,&s).await {return denied()}
    if !matches!(b["action"].as_str(),Some("capture"|"replay")) {return err(StatusCode::BAD_REQUEST,"Неизвестный эксперимент")}
    invoke_for_user(&st,&s,b).await
}
async fn invoke_for_user(st:&AppState,s:&Session,b:Value)->Response {
    let Ok(_lock)=RUN_LOCK.try_lock() else {return err(StatusCode::CONFLICT,"Другой эксперимент выполняется")};
    let Some(path)=user_config_path(st,s) else {return io_err()};
    match read_config(&path) {
        Ok(Some(_))=>{},
        Ok(None)=>return not_configured(),
        Err(())=>return io_err(),
    }
    let tool=std::env::var("RL_PVE_TOOL").unwrap_or_else(|_| if Path::new("platform/tools/pve_lab.py").is_file() {"platform/tools/pve_lab.py".into()} else {"tools/pve_lab.py".into()});
    let python=std::env::var("RL_PVE_PYTHON").unwrap_or_else(|_|"/usr/bin/python3".into());
    let mut cmd=Command::new(python);
    // Explicit, per-user private file. Never fall back to a shared global token.
    cmd.arg(tool).env("RL_PVE_CONFIG",path).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).kill_on_drop(true);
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

#[cfg(test)]
mod tests {
    use super::*;
    fn request()->Value {
        json!({"url":"https://kib.example:8006","tokenId":"release_lab_user@pve!lab","tokenSecret":"test-secret","vmids":[400],"tlsMode":"system"})
    }
    #[test]
    fn config_validates_and_masks_token() {
        let mut b=request();
        let c=parse_config(&b,None).unwrap();
        assert_eq!(c["token"],"release_lab_user@pve!lab=test-secret");
        let s=summary(Some(&c));
        assert_eq!(s["tokenId"],"release_lab_user@pve!lab");
        assert!(!s.to_string().contains("test-secret"));
        b["tokenSecret"]=json!("");
        assert_eq!(parse_config(&b,Some(&c)).unwrap(),c);
        b["url"]=json!("https://other.example:8006");
        assert!(parse_config(&b,Some(&c)).is_err());
    }
    #[test]
    fn config_rejects_bad_inputs() {
        for url in ["http://kib:8006","https://user@kib:8006","https://kib:8006/x","https://kib:8006?x=1","https://kib"] {
            let mut b=request();b["url"]=json!(url);assert!(parse_config(&b,None).is_err(),"{url}");
        }
        let mut b=request();b["tokenId"]=json!("user@pve!lab\nX-Header: 1");assert!(parse_config(&b,None).is_err());
        let mut b=request();b["vmids"]=json!([]);assert!(parse_config(&b,None).is_err());
        let mut b=request();b["ca"]=json!("/etc/shadow");assert!(parse_config(&b,None).is_err());
        let mut b=request();b["tlsMode"]=json!("insecure");assert!(parse_config(&b,None).is_err());
        b["confirmInsecure"]=json!(true);assert!(parse_config(&b,None).is_ok());
    }
    #[cfg(unix)]
    #[test]
    fn settings_file_is_private() {
        use std::os::unix::fs::PermissionsExt;
        let dir=std::env::temp_dir().join(format!("rl-pve-test-{}",crate::util::rand_token(12)));
        let p=dir.join("user.json");
        let c=parse_config(&request(),None).unwrap();
        assert!(read_config(&p).unwrap().is_none());
        write_config(&p,&c).unwrap();
        assert_eq!(fs::metadata(&dir).unwrap().permissions().mode()&0o777,0o700);
        assert_eq!(fs::metadata(&p).unwrap().permissions().mode()&0o777,0o600);
        assert_eq!(read_config(&p).unwrap().unwrap(),c);
        fs::set_permissions(&p,fs::Permissions::from_mode(0o644)).unwrap();
        assert!(read_config(&p).is_err());
        fs::remove_dir_all(&dir).unwrap();
    }
}
