#!/usr/bin/env python3
"""Isolated real Proxmox + os-autoinst experiment. Never creates or powers off VMs."""
import base64
import io
import json
import os
import pathlib
import re
import shutil
import signal
import socket
import ssl
import stat
import subprocess
import sys
import tempfile
import threading
import urllib.error
import urllib.parse
import urllib.request

MAX_PNG = 700_000
KEYS = {"ret", "up", "down", "left", "right", "tab", "esc", "spc"}
class LabError(Exception): pass

def config():
    p = pathlib.Path(os.environ.get("RL_PVE_CONFIG", "~/.config/release-lab/proxmox.json")).expanduser()
    try:
        with p.open() as f:
            if stat.S_IMODE(os.fstat(f.fileno()).st_mode) & 0o077:
                raise LabError("Конфигурация Proxmox должна иметь права 600")
            c = json.load(f)
    except FileNotFoundError:
        raise LabError("Создайте локальный файл ~/.config/release-lab/proxmox.json") from None
    if not isinstance(c, dict): raise LabError("Неверная конфигурация")
    try:
        u = urllib.parse.urlsplit(c["url"])
        if u.scheme != "https" or not u.hostname or u.username or u.password or u.path not in ("", "/") or u.query or u.fragment:
            raise ValueError()
        if u.port is None: raise ValueError()
        if not isinstance(c["vmids"], list) or not c["vmids"] or any(type(v) is not int or v < 100 for v in c["vmids"]):
            raise ValueError()
        if not c.get("token") and not (c.get("username") and c.get("password")):
            raise ValueError()
        c["url"] = c["url"].rstrip("/")
        return c
    except (ValueError, KeyError, TypeError):
        raise LabError("Проверьте https URL, vmids и учётные данные конфигурации") from None

class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, *args, **kwargs): return None

class PVE:
    def __init__(self, c):
        self.c = c
        self.ctx = ssl.create_default_context(cafile=c.get("ca") or None)
        self.opener = urllib.request.build_opener(urllib.request.ProxyHandler({}), NoRedirect(), urllib.request.HTTPSHandler(context=self.ctx))
        self.headers = {}
        if c.get("token"):
            self.headers["Authorization"] = "PVEAPIToken=" + c["token"]
        else:
            t = self.request("POST", "/access/ticket", {"username":c["username"],"password":c["password"]})
            self.headers = {"Cookie":"PVEAuthCookie=" + t["ticket"],"CSRFPreventionToken":t["CSRFPreventionToken"]}

    def request(self, method, path, form=None):
        data = urllib.parse.urlencode(form).encode() if form is not None else None
        req = urllib.request.Request(self.c["url"] + "/api2/json" + path, data=data, method=method, headers=self.headers)
        try:
            with self.opener.open(req, timeout=12) as res:
                raw = res.read(2_000_001)
                if len(raw) > 2_000_000: raise LabError("Слишком большой ответ Proxmox")
                return json.loads(raw)["data"]
        except urllib.error.HTTPError as e:
            raise LabError(f"Proxmox HTTP {e.code}: проверьте ACL/учётные данные") from None
        except (urllib.error.URLError, TimeoutError, ssl.SSLError):
            raise LabError("Нет защищённого соединения с Proxmox: проверьте адрес, сеть и CA") from None

    def inventory(self):
        rows = self.request("GET", "/cluster/resources?type=vm")
        result = []
        for v in rows:
            if v.get("type") == "qemu" and v.get("vmid") in self.c["vmids"] and not v.get("template") and re.fullmatch(r"[a-zA-Z0-9_-]+", v.get("node", "")):
                result.append({k:v.get(k) for k in ("vmid","node","name","status","maxcpu","maxmem")})
        return result

    def vm_path(self, vmid, requires_running=True):
        if type(vmid) is not int or vmid not in self.c["vmids"]: raise LabError("VMID не разрешён в тестовом списке")
        target = next((v for v in self.inventory() if v["vmid"] == vmid), None)
        if target is None: raise LabError("VM отсутствует или недоступна по ACL")
        if requires_running and target["status"] != "running": raise LabError("Сначала запустите тестовую ВМ в Proxmox")
        return "/nodes/" + target["node"] + "/qemu/" + str(vmid)

    def console(self, vmid):
        path = self.vm_path(vmid)
        ticket = self.request("POST", path + "/vncproxy", {"websocket":1})
        try:
            import websocket
        except ImportError:
            raise LabError("Установите python3-websocket") from None
        query = urllib.parse.urlencode({"port":ticket["port"], "vncticket":ticket["ticket"]})
        url = "wss:" + self.c["url"][6:] + "/api2/json" + path + "/vncwebsocket?" + query
        headers = [f"{k}: {v}" for k,v in self.headers.items() if k != "CSRFPreventionToken"]
        try:
            ws = websocket.create_connection(url, timeout=8, header=headers, subprotocols=["binary"], sslopt={"context":self.ctx}, http_no_proxy=["*"])
        except Exception:
            raise LabError("VNC WebSocket не подключился. Проверьте VM.Console, сертификат и поддержку токена вашей версией PVE; при необходимости используйте отдельную учётку с ticket") from None
        return ws, ticket.get("password") or ticket["ticket"]

def png(raw):
    try:
        from PIL import Image
        if not isinstance(raw, str) or len(raw)>MAX_PNG*4//3+8: raise ValueError()
        b = base64.b64decode(raw, validate=True)
        if len(b)>MAX_PNG: raise ValueError()
        with Image.open(io.BytesIO(b)) as im:
            if im.format != "PNG" or not (32 <= im.width <= 4096 and 32 <= im.height <= 4096 and im.width*im.height <= 8_500_000): raise ValueError()
            im.load()
            out=io.BytesIO()
            im.convert("RGB").save(out,format="PNG")
            return out.getvalue(), im.width, im.height
    except Exception:
        raise LabError("Нужен корректный PNG контрольного экрана (до 700 КБ)") from None

def write_needle(root, name, reference):
    img,w,h=png(reference)
    (root/(name+".png")).write_bytes(img)
    (root/(name+".json")).write_text(json.dumps({"tags":[name],"properties":[],"area":[{"xpos":0,"ypos":0,"width":w,"height":h,"type":"match","match":95}]}))

class Bridge:
    """One RFB client, ephemeral local TCP only; no VNC port on the network."""
    def __init__(self, ws):
        self.ws=ws
        self.listener=socket.socket()
        self.listener.bind(("127.0.0.1",0))
        self.listener.listen(1)
        self.listener.settimeout(1)
        self.port=self.listener.getsockname()[1]
        self.stop=threading.Event()
        self.conn=None
        self.thread=threading.Thread(target=self.serve,daemon=True)
        self.thread.start()
    def serve(self):
        try:
            while not self.stop.is_set():
                try: self.conn,_=self.listener.accept(); break
                except TimeoutError: continue
            if self.conn is None: return
            self.conn.settimeout(1)
            def inbound():
                try:
                    while not self.stop.is_set():
                        try: data=self.ws.recv()
                        except Exception as e:
                            if e.__class__.__name__=="WebSocketTimeoutException": continue
                            break
                        if not isinstance(data,bytes) or not data: break
                        self.conn.sendall(data)
                except OSError: pass
                finally: self.stop.set()
            t=threading.Thread(target=inbound,daemon=True); t.start()
            while not self.stop.is_set():
                try: chunk=self.conn.recv(65536)
                except TimeoutError: continue
                if not chunk: break
                self.ws.send_binary(chunk)
        except Exception: pass
        finally: self.stop.set()
    def close(self):
        self.stop.set()
        if self.conn:
            try: self.conn.shutdown(socket.SHUT_RDWR)
            except OSError: pass
            self.conn.close()
        self.listener.close()
        try: self.ws.close(timeout=1)
        except Exception: pass
        self.thread.join(2)

def run_engine(pve, req):
    engine=shutil.which("isotovideo")
    if not engine: raise LabError("Установите пакет os-autoinst (isotovideo)")
    vmid=req.get("vmid")
    action=req.get("action")
    if action not in ("capture","replay"): raise LabError("Неизвестный режим")
    steps=req.get("steps",[])
    if action=="replay":
        if not isinstance(steps,list) or not (1<=len(steps)<=4): raise LabError("Нужно от 1 до 4 шагов")
        for step in steps:
            if not isinstance(step,dict) or step.get("key") not in KEYS: raise LabError("Неверная клавиша")
        if req.get("confirm") != str(vmid): raise LabError("Подтвердите VMID тестовой ВМ")
    with tempfile.TemporaryDirectory(prefix="rl-oslab-") as tmp:
        root=pathlib.Path(tmp)
        case=root/"case"; needles=case/"needles"
        needles.mkdir(parents=True); (case/"tests").mkdir()
        commands=["select_console('sut');", "sleep 2;"]
        if action=="replay":
            for i,step in enumerate(steps):
                tag=f"before-{i}"
                write_needle(needles,tag,step.get("image"))
                commands += [f"assert_screen('{tag}', 30);",f"send_key('{step['key']}');"]
            write_needle(needles,"final",req.get("final"))
            commands.append("assert_screen('final', 60);")
        commands.append("save_screenshot;")
        (case/"main.pm").write_text("use strict; use warnings; use testapi; use autotest;\nautotest::loadtest('tests/experiment.pm');\n1;\n")
        (case/"tests"/"experiment.pm").write_text("use base 'basetest'; use strict; use warnings; use testapi;\nsub run {\n"+"\n".join(commands)+"\n}\n1;\n")
        ws,password=pve.console(vmid)
        bridge=Bridge(ws)
        try:
            hooks=root/"hooks"; hooks.mkdir()
            noop=hooks/"noop"; noop.write_text("#!/bin/sh\nexit 0\n"); noop.chmod(0o700)
            vars={"BACKEND":"generalhw","DISTRI":"releaselab","NAME":"experiment",
                  "CASEDIR":str(case),"PRODUCTDIR":str(case),"NEEDLES_DIR":str(needles),
                  "WORKER_HOSTNAME":"127.0.0.1","GENERAL_HW_VNC_IP":"127.0.0.1",
                  "GENERAL_HW_VNC_PORT":bridge.port,"GENERAL_HW_VNC_PASSWORD":password,"GENERAL_HW_NO_SERIAL":1,
                  "GENERAL_HW_CMD_DIR":str(hooks),"GENERAL_HW_POWERON_CMD":"noop","GENERAL_HW_POWEROFF_CMD":"noop"}
            (root/"vars.json").write_text(json.dumps(vars))
            # generalhw requires power hooks; these explicit no-op hooks never change VM power state.
            with (root/"engine.log").open("wb") as log:
                # The child has a private working dir and receives no Proxmox API credential.
                env={k:v for k,v in os.environ.items() if k in ("PATH","LANG","LC_ALL","HOME","TMPDIR")}
                proc=subprocess.Popen([engine],cwd=root,stdout=log,stderr=subprocess.STDOUT,env=env,start_new_session=True)
                try: rc=proc.wait(timeout=55 if action=="capture" else 220)
                except subprocess.TimeoutExpired:
                    os.killpg(proc.pid,signal.SIGKILL); proc.wait(); raise LabError("os-autoinst: истёк тайм-аут") from None
            result_dir=root/"testresults"
            result_files=list(result_dir.glob("result-experiment*.json"))
            results=[]
            for path in result_files:
                try: results.append(json.loads(path.read_text()))
                except (ValueError,OSError): pass
            # Transfer only safe result fields, not logs or variables containing VNC ticket.
            statuses=[r.get("result","unknown") for r in results if isinstance(r,dict)]
            images=sorted(result_dir.glob("*.png"),key=lambda p:p.stat().st_mtime)
            image=None
            if images:
                from PIL import Image
                with Image.open(images[-1]) as im:
                    b=io.BytesIO();im.convert("RGB").save(b,format="PNG")
                    if b.tell()<=MAX_PNG:image=base64.b64encode(b.getvalue()).decode()
            ok=rc==0 and bool(statuses) and all(s=="ok" for s in statuses)
            diagnostic=""
            if not ok:
                with (root/"engine.log").open("rb") as f:
                    f.seek(max(0,(root/"engine.log").stat().st_size-65536))
                    tail=f.read().decode(errors="replace")
                missing=re.findall(r"Need (?:test )?variable ['\"]?([A-Z_]{3,64})",tail)
                if missing: diagnostic="Движок требует переменную: "+", ".join(sorted(set(missing)))
                elif "assert_screen" in tail and ("timed out" in tail.lower() or "timeout" in tail.lower()): diagnostic="Не найден ожидаемый контрольный экран"
                elif re.search(r"vnc.{0,80}(error|fail|timeout|refused)",tail,re.I): diagnostic="Ошибка VNC в os-autoinst"
                else: diagnostic="Ошибка выполнения модуля; требуется проверка версии os-autoinst"
            if action=="capture" and image is None: ok=False
            return {"ok":ok,"mode":"real","exitCode":rc,"results":statuses,"image":image,"diagnostic":diagnostic,"message":"Движок завершил проверку" if ok else "Движок не подтвердил успех. Проверьте состояние ВМ и совместимость backend."}
        finally: bridge.close()

def main(req):
    c=config()
    p=PVE(c)
    if req.get("action")=="inventory":
        version=p.request("GET","/version")
        return {"mode":"real","connected":True,"version":version.get("version",""),"url":c["url"],"engine":bool(shutil.which("isotovideo")),"vms":p.inventory()}
    return run_engine(p,req)

if __name__=="__main__":
    try:
        req=json.load(sys.stdin)
        if not isinstance(req,dict): raise LabError("Неверный запрос")
        print(json.dumps(main(req),ensure_ascii=False))
    except LabError as e: print(json.dumps({"error":str(e)},ensure_ascii=False))
    except Exception as e: print(json.dumps({"error":"Ошибка лаборатории ("+type(e).__name__+"). Проверьте локальную конфигурацию и зависимости."},ensure_ascii=False))
