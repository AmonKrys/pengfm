import sys
from pathlib import Path
import tempfile
import unittest
import tomllib
sys.path.insert(0,str(Path(__file__).resolve().parents[1]))
from manager import DEFAULTS, load_config, save_config, scan_counts, data_directory

class ManagerTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.root = Path(self.tmp.name)
        self.music = self.root / 'Music space á'
        self.music.mkdir()
        self.data = self.root / 'data'
    def tearDown(self):
        self.tmp.cleanup()
    def config(self):
        return DEFAULTS | {'music_dir':str(self.music), 'station_name':'Rádio "BR"'}
    def test_roundtrip_and_startup_request(self):
        save_config(self.data,self.config())
        self.assertEqual(load_config(self.data),self.config())
        self.assertTrue((self.data/'select-custom-on-start').is_file())
    def test_invalid_directory_does_not_replace_valid_config(self):
        save_config(self.data,self.config())
        with self.assertRaises(ValueError): save_config(self.data,self.config()|{'music_dir':str(self.root/'missing')})
        self.assertEqual(load_config(self.data),self.config())
    def test_invalid_station(self):
        for name in ('','\n','a'*101,'hi\x00bye'):
            with self.assertRaises(ValueError): save_config(self.data,self.config()|{'station_name':name})
    def test_malformed_existing_config_is_not_overwritten(self):
        self.data.mkdir()
        p=self.data/'config.toml'
        p.write_text('music_dir = [')
        with self.assertRaises(tomllib.TOMLDecodeError): load_config(self.data)
        self.assertEqual(p.read_text(),'music_dir = [')
    def test_scan_sources_and_recursive(self):
        (self.music/'Rock').mkdir()
        (self.music/'Rock'/'a.FLAC').touch()
        (self.music/'other.mp3').touch()
        (self.music/'not-a-track.txt').touch()
        self.assertEqual(scan_counts(self.music,True),{'Root':1,'Rock':1})
        self.assertEqual(scan_counts(self.music,False),{'Root':1})
    def test_data_location(self):
        self.assertEqual(data_directory(self.root/'mods'),self.root/'mods/.pengvin/data/pengfm')
    def test_unknown_config_not_destroyed(self):
        self.data.mkdir(); (self.data/'config.toml').write_text('future_option = true\n')
        with self.assertRaises(ValueError): load_config(self.data)

if __name__ == '__main__': unittest.main()
