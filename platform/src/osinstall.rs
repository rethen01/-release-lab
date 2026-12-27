//! Typed infrastructure operations for the OS installation scenario builder.
//! No external calls: the current driver is simulation only. The catalog is shared with the UI.
use std::collections::{HashMap, HashSet};
use std::time::Duration;
use serde_json::{json, Value};
use crate::driver::HvResult;

#[derive(Clone, Copy)]
struct Arg {
    key: &'static str,
    label: &'static str,
    default: &'static str,
    kind: &'static str,
    required: bool,
}
#[derive(Clone, Copy)]
struct Operation {
    id: &'static str,
    title: &'static str,
    category: &'static str,
    args: &'static [Arg],
}
const fn arg(key: &'static str, label: &'static str, default: &'static str, kind: &'static str) -> Arg {
    Arg {key, label, default, kind, required:true}
}
const CREATE: &[Arg] = &[
    arg("node","Узел Proxmox","pve","name"),
    arg("storage","Хранилище","local-lvm","name"),
    arg("bridge","Сетевой bridge","vmbr0","name"),
    arg("cpu","vCPU","2","cpu"),
    arg("ram_mb","RAM, МБ","4096","ram"),
    arg("disk_gb","Диск, ГБ","32","disk"),
];
const ISO: &[Arg] = &[arg("iso","ISO (storage:iso/file.iso)","local:iso/install.iso","iso")];
const EXPECT: &[Arg] = &[arg("expected","Ожидаемый текст или признак экрана","Установщик готов","text"),arg("timeout_s","Таймаут, сек","120","timeout")];
const KEY: &[Arg] = &[arg("key","Клавиша","Enter","key")];
const TIMEOUT: &[Arg] = &[arg("timeout_s","Таймаут, сек","600","timeout")];
const PORT: &[Arg] = &[arg("port","TCP-порт","22","port"),arg("timeout_s","Таймаут, сек","60","timeout")];
const SNAPSHOT: &[Arg] = &[arg("snapshot","Имя снапшота","os-installed","name")];
const OPS: &[Operation] = &[
    Operation{id:"create_vm",title:"Создать пустую ВМ",category:"Гипервизор",args:CREATE},
    Operation{id:"attach_iso",title:"Подключить ISO",category:"Гипервизор",args:ISO},
    Operation{id:"start_vm",title:"Запустить ВМ с ISO",category:"Гипервизор",args:&[]},
    Operation{id:"wait_screen",title:"Дождаться экрана",category:"Ожидание",args:EXPECT},
    Operation{id:"send_key",title:"Нажать клавишу",category:"Консоль",args:KEY},
    Operation{id:"wait_install",title:"Дождаться завершения установки",category:"Ожидание",args:EXPECT},
    Operation{id:"boot_disk",title:"Отключить ISO и загрузить с диска",category:"Гипервизор",args:&[]},
    Operation{id:"wait_login",title:"Дождаться экрана входа",category:"Ожидание",args:EXPECT},
    Operation{id:"get_ip",title:"Получить IP по DHCP",category:"Проверка",args:TIMEOUT},
    Operation{id:"check_tcp",title:"Проверить TCP-доступность",category:"Проверка",args:PORT},
    Operation{id:"snapshot",title:"Создать контрольный снапшот",category:"Гипервизор",args:SNAPSHOT},
];
const KEYS: &[&str] = &["Enter","Tab","Escape","Space","Up","Down","Left","Right","Backspace"];
fn operation(id: &str) -> Option<&'static Operation> { OPS.iter().find(|o| o.id==id) }

pub fn catalog() -> Value {
    Value::Array(OPS.iter().map(|o| json!({"id":o.id,"title":o.title,"category":o.category,
        "args":o.args.iter().map(|a|json!({"key":a.key,"label":a.label,"default":a.default,"kind":a.kind,"required":a.required,
            "options":if a.kind=="key" {json!(KEYS)} else {Value::Null}})).collect::<Vec<_>>()})).collect())
}
fn valid_param_name(s: &str) -> bool { !s.is_empty() && s.len()<=64 && s.chars().all(|c| c.is_ascii_alphanumeric() || c=='_' || c=='-') }
fn bounded_text(s: &str, max: usize)->bool { !s.trim().is_empty() && s.chars().count()<=max && !s.chars().any(char::is_control) }
fn within(s:&str,min:u64,max:u64)->bool { s.parse::<u64>().is_ok_and(|v| v>=min&&v<=max) }
fn validate_arg(a:&Arg,s:&str)->Result<(),String> {
    let ok=match a.kind {
        "cpu"=>within(s,1,128),
        "ram"=>within(s,512,262144),
        "disk"=>within(s,4,8192),
        "timeout"=>within(s,1,7200),
        "port"=>within(s,1,65535),
        "key"=>KEYS.contains(&s),
        "name"=>bounded_text(s,96)&&s.chars().all(|c|c.is_ascii_alphanumeric()||matches!(c,'-'|'_'|'.')),
        "iso"=>bounded_text(s,180)&&s.contains(":iso/")&&s.ends_with(".iso")&&!s.contains(".."),
        _=>bounded_text(s,200),
    };
    if ok {Ok(())} else {Err(format!("Некорректное значение «{}»",a.label))}
}
fn ref_name(v:&Value)->Option<&str> {
    let o=v.as_object()?;
    if o.len()!=1 {return None;}
    v["param"].as_str().filter(|x|valid_param_name(x))
}
pub fn validate_step(step:&Value, params:&[Value])->Result<(),String> {
    if step["type"]!="infra" || !step["title"].as_str().is_some_and(|s|bounded_text(s,120)) {return Err("некорректный инфраструктурный шаг".into())}
    let op=operation(step["operation"].as_str().unwrap_or("")).ok_or("неизвестная инфраструктурная операция")?;
    let args=step["args"].as_object().ok_or("args должен быть объектом")?;
    if args.len()!=op.args.len() || args.keys().any(|k|!op.args.iter().any(|a|a.key==k.as_str())) {return Err("лишние или отсутствующие аргументы операции".into())}
    for a in op.args {
        let v=args.get(a.key).ok_or("нет аргумента")?;
        if let Some(s)=v.as_str(){validate_arg(a,s)?}
        else {
            let key=ref_name(v).ok_or("аргумент должен быть строкой или ссылкой на параметр")?;
            if !params.iter().any(|p|p["key"].as_str()==Some(key) && p["secret"].as_bool()==Some(false)){
                return Err("ссылка на необъявленный или секретный параметр".into())
            }
        }
    }
    Ok(())
}
pub struct ResolvedStep { pub id:String, pub args:HashMap<String,String> }
pub fn resolve_step(step:&Value, scenario:&Value, values:&Value)->Result<ResolvedStep,String>{
    let op=operation(step["operation"].as_str().unwrap_or("")).ok_or("неизвестная операция")?;
    let mut args=HashMap::new();
    for a in op.args {
        let v=&step["args"][a.key];
        let value=if let Some(s)=v.as_str(){s.to_owned()}else{
            let key=ref_name(v).ok_or("неверная ссылка")?;
            let p=scenario["params"].as_array().and_then(|r|r.iter().find(|p|p["key"].as_str()==Some(key))).ok_or("параметр не объявлен")?;
            values.get(key).and_then(Value::as_str).or_else(||p["example"].as_str()).unwrap_or("").to_string()
        };
        validate_arg(a,&value)?;
        args.insert(a.key.to_string(),value);
    }
    Ok(ResolvedStep{id:op.id.into(),args})
}
pub fn preflight(scenario:&Value,values:&Value)->Result<(),String>{
    for stage in scenario["stages"].as_array().into_iter().flatten(){
        for step in stage["steps"].as_array().into_iter().flatten().filter(|s|s["type"]=="infra"){
            resolve_step(step,scenario,values).map_err(|e|format!("{}: {e}",step["title"].as_str().unwrap_or("Шаг")))?;
        }
    }
    Ok(())
}
/// State per run; verify the sequence. A simulated screen match is never labelled as an actual console observation.
#[derive(Default)]
pub struct SimState {
    created:bool, iso:bool, running:bool, screen:bool, installed:bool, disk:bool, login:bool, ip:bool, checked:bool,
    snapshots:HashSet<String>,
}
impl SimState {
    fn apply(&mut self,step:&ResolvedStep,name:&str)->Result<String,String>{
        let get=|key:&str|step.args.get(key).map(String::as_str).unwrap_or("");
        let require=|ok:bool,msg:&str|if ok {Ok(())}else{Err(msg.to_string())};
        let result=match step.id.as_str(){
            "create_vm"=>{require(!self.created,"ВМ уже создана в текущем прогоне")?;self.created=true;format!("Пустая ВМ {name}: node={}, storage={}, bridge={}, vCPU={}, RAM={} МБ, disk={} ГБ",get("node"),get("storage"),get("bridge"),get("cpu"),get("ram_mb"),get("disk_gb"))},
            "attach_iso"=>{require(self.created&&!self.running,"Перед подключением ISO создайте выключенную ВМ")?;self.iso=true;format!("ISO {} подключён как CD-ROM",get("iso"))},
            "start_vm"=>{require(self.created&&self.iso&&!self.running,"Сначала создайте ВМ и подключите ISO")?;self.running=true;"Запуск с ISO".into()},
            "wait_screen"=>{require(self.running&&self.iso&&!self.installed,"Консоль установщика ещё не запущена")?;self.screen=true;format!("Условие «{}», таймаут {} сек. Совпадение экрана эмулировано.",get("expected"),get("timeout_s"))},
            "send_key"=>{require(self.running&&self.iso&&self.screen&&!self.installed,"Перед клавишей добавьте ожидание ожидаемого экрана")?;self.screen=false;format!("Отправка клавиши {} в консоль эмулирована",get("key"))},
            "wait_install"=>{require(self.running&&self.iso,"ВМ не загружена с ISO")?;self.installed=true;format!("Условие завершения «{}», таймаут {} сек. Установка эмулирована.",get("expected"),get("timeout_s"))},
            "boot_disk"=>{require(self.installed,"Сначала дождитесь завершения установки")?;self.iso=false;self.disk=true;self.running=true;"ISO отключён, загрузка с диска эмулирована".into()},
            "wait_login"=>{require(self.disk&&self.running,"Сначала загрузите ВМ с диска")?;self.login=true;format!("Условие «{}», таймаут {} сек. Экран входа эмулирован.",get("expected"),get("timeout_s"))},
            "get_ip"=>{require(self.login,"Сначала дождитесь экрана входа")?;self.ip=true;format!("Ожидание DHCP до {} сек. Получение IP эмулировано; реальный адрес не назначен.",get("timeout_s"))},
            "check_tcp"=>{require(self.ip,"Сначала получите IP")?;self.checked=true;format!("Проверка порта {}, таймаут {} сек. Сетевой запрос не отправлялся.",get("port"),get("timeout_s"))},
            "snapshot"=>{require(self.checked,"Снапшот разрешён после проверки доступности")?;require(self.snapshots.insert(get("snapshot").to_owned()),"Снапшот с таким именем уже выполнен в прогоне")?;format!("Контрольная точка {} эмулирована",get("snapshot"))},
            _=>return Err("неизвестная операция".into()),
        };
        Ok(result)
    }
    pub async fn perform(&mut self,step:&ResolvedStep,name:&str)->HvResult {
        let r=self.apply(step,name);
        let ms=180;
        tokio::time::sleep(Duration::from_millis(ms)).await;
        match r {
            Ok(output)=>HvResult{ok:true,ms,output:format!("[СИМУЛЯЦИЯ] {output}"),simulated:true},
            Err(error)=>HvResult{ok:false,ms,output:format!("[СИМУЛЯЦИЯ] {error}"),simulated:true},
        }
    }
}

#[cfg(test)]
mod tests{
    use super::*;
    #[test] fn rejects_key_before_wait(){
        let mut state=SimState::default();let step=ResolvedStep{id:"send_key".into(),args:HashMap::from([("key".into(),"Enter".into())])};
        assert!(state.apply(&step,"vm").is_err());
    }
    #[test] fn unknown_and_secret_parameters_rejected(){
        let params=vec![json!({"key":"secret","secret":true})];
        assert!(validate_step(&json!({"type":"infra","title":"Key","operation":"send_key","args":{"key":{"param":"secret"}}}),&params).is_err());
        assert!(validate_step(&json!({"type":"infra","title":"Key","operation":"shell","args":{}}),&[]).is_err());
        assert!(validate_step(&json!({"type":"infra","title":"Key","operation":"send_key","args":{"key":"Enter"}}),&[]).is_ok());
    }
}
