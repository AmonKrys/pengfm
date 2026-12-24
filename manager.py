#!/usr/bin/env python3
"""PengFM local library manager. No network, no live process injection."""
import argparse
import json
import os
from pathlib import Path
import tempfile
import tomllib

EXTENSIONS = {'.mp3', '.flac', '.wav', '.ogg', '.m4a', '.aac', '.alac'}
DEFAULTS = {'station_name': 'PengFM', 'music_dir': '', 'recursive': True, 'logo_path': ''}

def data_directory(mods):
    return Path(mods).expanduser().resolve() / '.pengvin' / 'data' / 'pengfm'

def load_config(directory):
    path = directory / 'config.toml'
    if not path.exists():
        return DEFAULTS.copy()
    with path.open('rb') as file:
        data = tomllib.load(file)
    unknown = data.keys() - DEFAULTS.keys()
    if unknown:
        raise ValueError('Configuração de outra versão; edição recusada: ' + ', '.join(sorted(unknown)))
    result = DEFAULTS | data
    for key, default in DEFAULTS.items():
        if type(result[key]) is not type(default):
            raise ValueError('Tipo inválido: ' + key)
    return result

def atomic_text(path, text):
    path.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.NamedTemporaryFile(mode='w', encoding='utf-8', dir=path.parent, prefix='.'+path.name, delete=False) as file:
        tmp = Path(file.name)
        file.write(text)
        file.flush()
        os.fsync(file.fileno())
    try:
        os.replace(tmp, path)
    finally:
        tmp.unlink(missing_ok=True)

def save_config(directory, values):
    if set(values) != set(DEFAULTS) or any(type(values[k]) is not type(v) for k,v in DEFAULTS.items()):
        raise ValueError('Configuração inválida')
    raw = values['music_dir']
    path = Path(raw).expanduser().resolve() if raw else directory / 'music'
    if not raw:
        path.mkdir(parents=True, exist_ok=True)
    if not path.is_dir():
        raise ValueError('Pasta de músicas não encontrada')
    name = values['station_name'].strip()
    if not name or len(name.encode('utf-8')) > 100 or any(ord(c) < 32 for c in name):
        raise ValueError('Nome da rádio inválido (1–100 bytes, sem caracteres de controle)')
    logo = values['logo_path']
    if logo:
        logo_path = Path(logo).expanduser().resolve()
        if not logo_path.is_file() or not 0 < logo_path.stat().st_size <= 4 * 1024 * 1024:
            raise ValueError('Ícone inválido; use um arquivo de até 4 MiB')
    # JSON string escaping produces valid TOML basic strings for these scalar settings.
    text = ''.join(f'{k} = {json.dumps(v, ensure_ascii=False)}\n' for k,v in (values | {'station_name': name}).items())
    tomllib.loads(text)
    atomic_text(directory / 'config.toml', text)
    atomic_text(directory / 'select-custom-on-start', '1\n')

def scan_counts(directory, recursive):
    counts = {}
    if not directory.is_dir():
        raise ValueError('Pasta de músicas não encontrada')
    def failed(error):
        raise error
    for root, dirs, files in os.walk(directory, followlinks=False, onerror=failed):
        if not recursive:
            dirs[:] = []
        label = str(Path(root).relative_to(directory))
        if label == '.':
            label = 'Root'
        count = sum(Path(f).suffix.lower() in EXTENSIONS for f in files)
        if count:
            counts[label] = count
    return counts

def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--mods', default=os.environ.get('PENGVIN_MODS_DIR', '~/.local/share/PengVIn/mods'))
    args = parser.parse_args()
    import tkinter as tk
    from tkinter import ttk, filedialog, messagebox
    import queue
    import threading
    directory = data_directory(args.mods)
    root = tk.Tk()
    root.title('PengFM • Music Manager')
    root.geometry('820x560')
    root.minsize(660, 460)
    try:
        config = load_config(directory)
    except Exception as exc:
        messagebox.showerror('PengFM', f'Configuração não aberta: {exc}')
        root.destroy()
        return
    style = ttk.Style(root)
    style.theme_use('clam')
    style.configure('.', font=('Sans', 11))
    frame = ttk.Frame(root, padding=20)
    frame.pack(fill='both', expand=True)
    frame.columnconfigure(1, weight=1)
    frame.rowconfigure(6, weight=1)
    ttk.Label(frame, text='PengFM', font=('Sans', 25, 'bold')).grid(row=0, column=0, columnspan=3, sticky='w')
    ttk.Label(frame, text='Gerencie sua biblioteca. Feche o jogo antes de salvar.').grid(row=1, column=0, columnspan=3, sticky='w', pady=(0,15))
    name = tk.StringVar(value=config['station_name'])
    folder = tk.StringVar(value=config['music_dir'] or str(directory / 'music'))
    logo = tk.StringVar(value=config['logo_path'])
    recursive = tk.BooleanVar(value=config['recursive'])
    def choose():
        chosen = filedialog.askdirectory(initialdir=str(Path(folder.get()).expanduser()))
        if chosen:
            folder.set(chosen)
    def choose_logo():
        chosen = filedialog.askopenfilename(filetypes=[('Images','*.png *.jpg *.jpeg'), ('All files','*')])
        if chosen:
            logo.set(chosen)
    for row, label, value in [(2, 'Nome', name), (3, 'Músicas', folder), (4, 'Logo', logo)]:
        ttk.Label(frame, text=label).grid(row=row,column=0,sticky='w',pady=5)
        ttk.Entry(frame, textvariable=value).grid(row=row,column=1,sticky='ew',padx=8)
    ttk.Button(frame,text='Escolher…',command=choose).grid(row=3,column=2)
    ttk.Button(frame,text='Escolher…',command=choose_logo).grid(row=4,column=2)
    ttk.Checkbutton(frame,text='Incluir subpastas (fontes de rádio)',variable=recursive).grid(row=5,column=1,sticky='w',pady=8)
    listing = ttk.Treeview(frame, columns=('count',), show='tree headings')
    listing.heading('#0',text='Fonte local')
    listing.heading('count',text='Faixas encontradas')
    listing.column('count',width=130,anchor='e')
    listing.grid(row=6,column=0,columnspan=3,sticky='nsew')
    status = tk.StringVar(value='Pronto. Escolha sua biblioteca e use Verificar.')
    ttk.Label(frame,textvariable=status,wraplength=740).grid(row=7,column=0,columnspan=3,sticky='w',pady=8)
    buttons=ttk.Frame(frame)
    buttons.grid(row=8,column=0,columnspan=3,sticky='ew')
    results=queue.Queue()
    scan_generation=0
    def scan():
        nonlocal scan_generation
        scan_generation += 1
        generation=scan_generation
        selected=Path(folder.get()).expanduser()
        recurse=recursive.get()
        status.set('Verificando arquivos…')
        scan_button.configure(state='disabled')
        def work():
            try: results.put((generation, selected, recurse, scan_counts(selected,recurse), None))
            except Exception as exc: results.put((generation, selected, recurse, {}, str(exc)))
        threading.Thread(target=work,daemon=True).start()
    def poll():
        try:
            while True:
                generation, selected, recurse, counts, error=results.get_nowait()
                if generation != scan_generation: continue
                scan_button.configure(state='normal')
                listing.delete(*listing.get_children())
                if selected != Path(folder.get()).expanduser() or recurse != recursive.get():
                    status.set('Seleção mudou; verifique novamente.')
                    continue
                if error:
                    status.set('Falha: '+error)
                    continue
                listing.insert('', 'end', text='Todas as músicas', values=(sum(counts.values()),))
                for label, count in sorted(counts.items()):
                    listing.insert('', 'end', text=label, values=(count,))
                status.set(f'{sum(counts.values())} arquivos em {len(counts)} fontes. Formato detectado pela extensão; decodificação ainda não testada.')
        except queue.Empty: pass
        root.after(150,poll)
    def save():
        if not messagebox.askyesno('PengFM','O jogo está fechado? Salvar para a próxima inicialização?'): return
        try:
            values={'station_name':name.get(),'music_dir':folder.get(),'logo_path':logo.get(),'recursive':recursive.get()}
            save_config(directory,values)
            status.set('Configuração salva. A seleção Custom será solicitada na próxima inicialização do mod.')
        except Exception as exc:
            messagebox.showerror('PengFM',str(exc))
    scan_button=ttk.Button(buttons,text='Verificar biblioteca',command=scan)
    scan_button.pack(side='left')
    ttk.Button(buttons,text='Salvar configuração',command=save).pack(side='right')
    root.after(150,poll)
    root.mainloop()
if __name__=='__main__':
    main()
