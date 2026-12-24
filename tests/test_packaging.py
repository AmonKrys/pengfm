"""Script integration tests; simulated Cargo, real ELF validation and file operations."""
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest

SOURCE = Path(__file__).resolve().parents[1]

class PackagingTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory(prefix='pengfm-test-')
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name) / 'project'
        shutil.copytree(SOURCE, self.root, ignore=shutil.ignore_patterns('target','dist','.pengfm-build.lock','compile.log','__pycache__'))
        self.bin = Path(self.temp.name) / 'bin'
        self.bin.mkdir()
        self.env = os.environ | {'PATH': str(self.bin) + ':' + os.environ['PATH']}
        (self.bin/'rustc').write_text('#!/bin/sh\necho "rustc simulated for packaging test"\n')
        (self.bin/'cargo').write_text('''#!/bin/bash
set -eu
case "$1" in
--version) echo 'cargo simulated for packaging test';;
build)
  if [[ "${FAIL_PHASE:-}" == build ]]; then echo 'simulated rust error'; exit 101; fi
  mkdir -p "$CARGO_TARGET_DIR/release"
  if [[ "${FAIL_PHASE:-}" != elf ]]; then
    printf 'void pengvin_mod_entry(void) {}\\n' | cc -x c -shared -fPIC -o "$CARGO_TARGET_DIR/release/libpengfm.so" -
  else printf 'invalid ELF' > "$CARGO_TARGET_DIR/release/libpengfm.so"; fi;;
test) if [[ "${FAIL_PHASE:-}" == tests ]]; then echo 'simulated test failure'; exit 101; fi;;
*) exit 2;;
esac
''')
        for p in self.bin.iterdir(): p.chmod(0o755)
        self.mods = Path(self.temp.name)/'mods'
        self.mods.mkdir()

    def run_script(self, name, *args, fail=''):
        return subprocess.run(['bash',str(self.root/name),*map(str,args)],env=self.env|{'FAIL_PHASE':fail},capture_output=True,text=True,timeout=25)

    def assert_pass(self,result):
        self.assertEqual(result.returncode,0,result.stdout+result.stderr)

    def test_build_failure_has_no_dist_and_explicit_phase(self):
        result=self.run_script('compilar.sh',fail='build')
        self.assertEqual(result.returncode,101)
        self.assertFalse((self.root/'dist').exists())
        self.assertIn('fase=build',result.stdout+result.stderr)
        self.assertIn('simulated rust error',(self.root/'compile.log').read_text())

    def test_failed_tests_invalidate_existing_package(self):
        self.assert_pass(self.run_script('compilar.sh'))
        result=self.run_script('compilar.sh',fail='tests')
        self.assertEqual(result.returncode,101)
        self.assertFalse((self.root/'dist/.build-ok').exists())
        self.assertIn('fase=tests',result.stdout+result.stderr)
        self.assertNotEqual(self.run_script('instalar.sh',self.mods).returncode,0)

    def test_invalid_elf_not_published(self):
        result=self.run_script('compilar.sh',fail='elf')
        self.assertNotEqual(result.returncode,0)
        self.assertFalse((self.root/'dist').exists())
        self.assertIn('fase=validate-elf',result.stdout+result.stderr)

    def test_verified_install_preserves_persistent_data(self):
        self.assert_pass(self.run_script('compilar.sh'))
        old=self.mods/'pengfm'; old.mkdir(); (old/'old_file').write_text('obsolete')
        data=self.mods/'.pengvin/data/pengfm/music'; data.mkdir(parents=True); (data/'song.mp3').write_bytes(b'my music')
        self.assert_pass(self.run_script('instalar.sh',self.mods))
        self.assertFalse((old/'old_file').exists())
        self.assertTrue((old/'libpengfm.so').is_file())
        self.assertEqual((data/'song.mp3').read_bytes(),b'my music')
        self.assertFalse(list(self.mods.parent.glob('.pengfm-install.*')))

    def test_provenance_documents_are_installed_and_verified(self):
        self.assert_pass(self.run_script('compilar.sh'))
        docs = ('THIRD_PARTY_NOTICES.md', 'CHANGELOG.md', 'ROADMAP.md', 'docs/GUIDE.md', 'images/banner.svg')
        self.assert_pass(self.run_script('instalar.sh', self.mods))
        for name in docs:
            self.assertEqual((self.mods/'pengfm'/name).read_bytes(), (self.root/name).read_bytes())
        (self.root/'dist/pengfm/THIRD_PARTY_NOTICES.md').write_text('tampered')
        self.assertNotEqual(self.run_script('instalar.sh', self.mods).returncode, 0)
        self.assertEqual((self.mods/'pengfm/THIRD_PARTY_NOTICES.md').read_bytes(), (self.root/'THIRD_PARTY_NOTICES.md').read_bytes())

    def test_tampered_binary_or_manifest_is_refused(self):
        self.assert_pass(self.run_script('compilar.sh'))
        (self.root/'dist/pengfm/libpengfm.so').write_bytes(b'bad')
        self.assertNotEqual(self.run_script('instalar.sh',self.mods).returncode,0)
        self.assertFalse((self.mods/'pengfm').exists())
        self.assert_pass(self.run_script('compilar.sh'))
        (self.root/'dist/.build-ok').write_text('')
        self.assertNotEqual(self.run_script('instalar.sh',self.mods).returncode,0)

if __name__=='__main__': unittest.main()
