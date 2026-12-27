import base64
import io
import json
import os
import pathlib
import tempfile
import unittest
from unittest.mock import patch, Mock
from PIL import Image
import pve_lab as p

class LabTests(unittest.TestCase):
    def config_fixture(self, directory):
        path=pathlib.Path(directory)/"pve.json"
        path.write_text(json.dumps({"url":"https://pve.example:8006","token":"rl@pve!lab=test","vmids":[111,112]}))
        path.chmod(0o600)
        return path
    def test_config_0600(self):
        with tempfile.TemporaryDirectory() as d:
            f=self.config_fixture(d)
            with patch.dict(os.environ,{"RL_PVE_CONFIG":str(f)}):
                self.assertEqual(p.config()["vmids"],[111,112])
                f.chmod(0o644)
                with self.assertRaises(p.LabError): p.config()
    def test_allowlist_inventory_and_no_unscoped_access(self):
        c={"url":"https://pve.example:8006","token":"x","vmids":[111]}
        pv=p.PVE(c)
        pv.request=Mock(return_value=[
            {"type":"qemu","vmid":111,"node":"pve","status":"running"},
            {"type":"qemu","vmid":112,"node":"pve","status":"running"},
            {"type":"lxc","vmid":111,"node":"pve","status":"running"},
        ])
        self.assertEqual([x["vmid"] for x in pv.inventory()],[111])
        self.assertEqual(pv.vm_path(111),"/nodes/pve/qemu/111")
        with self.assertRaises(p.LabError): pv.vm_path(112)
        with self.assertRaises(p.LabError): pv.vm_path("111")
    def test_needle_image_and_tag(self):
        b=io.BytesIO();Image.new("RGB",(64,64),"black").save(b,format="PNG")
        with tempfile.TemporaryDirectory() as d:
            p.write_needle(pathlib.Path(d),"before-0",base64.b64encode(b.getvalue()).decode())
            data=json.loads((pathlib.Path(d)/"before-0.json").read_text())
            self.assertEqual(data["tags"],["before-0"])
            self.assertEqual(data["area"][0]["width"],64)
        with self.assertRaises(p.LabError): p.png("not png")
    def test_no_actions_without_confirmation(self):
        client=Mock()
        with patch("pve_lab.shutil.which",return_value="/fake/isotovideo"):
            with self.assertRaises(p.LabError):
                p.run_engine(client,{"action":"replay","vmid":111,"steps":[{"key":"ret"}]})
            with self.assertRaises(p.LabError):
                p.run_engine(client,{"action":"replay","vmid":111,"confirm":"111","steps":[{"key":"exec arbitrary"}]})
        client.console.assert_not_called()
    def test_inventory_no_engine(self):
        pv=Mock();pv.request.return_value={"version":"8.4"};pv.inventory.return_value=[]
        with patch("pve_lab.config",return_value={"url":"https://pve.example:8006"}),patch("pve_lab.PVE",return_value=pv),patch("pve_lab.shutil.which",return_value=None):
            data=p.main({"action":"inventory"})
            self.assertTrue(data["connected"])
            self.assertFalse(data["engine"])
            self.assertEqual(data["mode"],"real")
if __name__=="__main__":unittest.main()
