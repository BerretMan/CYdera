// Widget de la barre du haut : chrono de révisions de Cydera.
// Lit ~/.local/share/cydera/widget.json (écrit par l'appli, qui le supprime quand l'option est
// désactivée) et dépose des commandes dans widget-cmd/<ms>-<n>.start|pause, comme les widgets
// Android : l'appli (ou, fermée, son prochain lancement) les rejoue à l'heure exacte du clic.
import GLib from 'gi://GLib';
import Gio from 'gi://Gio';
import St from 'gi://St';
import Clutter from 'gi://Clutter';
import * as Main from 'resource:///org/gnome/shell/ui/main.js';
import * as PanelMenu from 'resource:///org/gnome/shell/ui/panelMenu.js';
import * as PopupMenu from 'resource:///org/gnome/shell/ui/popupMenu.js';
import {Extension} from 'resource:///org/gnome/shell/extensions/extension.js';

const DIR = GLib.build_filenamev([GLib.get_user_data_dir(), 'cydera']);
const STATE = GLib.build_filenamev([DIR, 'widget.json']);
const CMDS = GLib.build_filenamev([DIR, 'widget-cmd']);
const MAX_SUBJECT = 22;

function readState() {
    try {
        const [ok, bytes] = GLib.file_get_contents(STATE);
        return ok ? JSON.parse(new TextDecoder().decode(bytes)) : null;
    } catch (_e) {
        return null;
    }
}

// Commandes en attente (appuis pas encore rejoués), dans l'ordre chronologique.
function pendingCmds() {
    const out = [];
    try {
        const en = Gio.File.new_for_path(CMDS).enumerate_children('standard::name', 0, null);
        let info;
        while ((info = en.next_file(null)) !== null) {
            const m = info.get_name().match(/^(\d+)-[^.]*\.(start|pause|select|part)$/);
            if (m) out.push([parseInt(m[1]), m[2]]);
        }
    } catch (_e) { /* dossier absent : rien en attente */ }
    return out.sort((a, b) => a[0] - b[0]);
}

function today() {
    const d = new Date();
    const p = n => String(n).padStart(2, '0');
    return `${d.getFullYear()}-${p(d.getMonth() + 1)}-${p(d.getDate())}`;
}

const hms = s => {
    s = Math.max(0, Math.floor(s));
    const p = n => String(n).padStart(2, '0');
    return `${p(Math.floor(s / 3600))}:${p(Math.floor(s / 60) % 60)}:${p(s % 60)}`;
};

export default class CyderaChrono extends Extension {
    enable() {
        this._menuKey = null;
        this._button = new PanelMenu.Button(0.0, 'CyderaChrono', false);
        const box = new St.BoxLayout({style_class: 'panel-status-menu-box'});
        this._icon = new St.Label({text: '⏱', y_align: Clutter.ActorAlign.CENTER});
        this._label = new St.Label({text: '', y_align: Clutter.ActorAlign.CENTER, style: 'margin-left: 6px;'});
        box.add_child(this._icon);
        box.add_child(this._label);
        this._button.add_child(box);
        // le clic ouvre le menu tout seul (PanelMenu.Button) : ne pas le rebasculer ici
        Main.panel.addToStatusArea(this.uuid, this._button, 0, 'right');
        this._update();
        this._timer = GLib.timeout_add(GLib.PRIORITY_DEFAULT, 500, () => {
            this._update();
            return GLib.SOURCE_CONTINUE;
        });
    }

    // État affiché : widget.json + appuis en attente, comme le widget Android.
    _state() {
        const st = readState();
        if (!st) return null;
        if (st.day !== today()) st.today_secs = 0;
        for (const [ms, cmd] of pendingCmds()) {
            if (cmd === 'select' || cmd === 'part') continue;
            if (!st.subject) break;
            if (cmd === 'start' && !st.running) {
                st.running = true;
                st.start_ms = ms;
            } else if (cmd === 'pause' && st.running) {
                st.today_secs += Math.max(0, (ms - st.start_ms) / 1000);
                st.running = false;
                st.start_ms = 0;
            }
        }
        return st;
    }

    _update() {
        const st = this._state();
        this._button.visible = st !== null;
        if (!st) return;
        this._rebuildMenu(st);
        if (!st.subject) {
            this._icon.set_text('⏱');
            this._label.set_text('Choisir une matière');
            this._button.remove_style_pseudo_class('active');
            return;
        }
        const secs = st.today_secs + (st.running ? (Date.now() - st.start_ms) / 1000 : 0);
        let subject = st.subject.toUpperCase();
        if (subject.length > MAX_SUBJECT) subject = `${subject.slice(0, MAX_SUBJECT - 1)}…`;
        this._icon.set_text(st.running ? '⏸' : '▶');
        this._label.set_text(`${hms(secs)} · ${subject}${st.part ? ` (${st.part})` : ''}`);
        if (st.running)
            this._button.add_style_pseudo_class('active');
        else
            this._button.remove_style_pseudo_class('active');
    }

    // Menu du clic : chrono, liste des matières (changer de matière), ouverture de l'appli.
    // Reconstruit hors ouverture quand l'état change.
    _rebuildMenu(st) {
        const menu = this._button.menu;
        const subjects = st?.subjects ?? [];
        const parts = st?.parts ?? [];
        const key = JSON.stringify([subjects, parts, st?.subject ?? '', st?.part ?? '', st?.running ?? false]);
        if (key !== this._menuKey && !menu.isOpen) {
            this._menuKey = key;
            menu.removeAll();
            if (st?.subject) {
                const t = new PopupMenu.PopupMenuItem(st.running ? '⏸  Mettre en pause' : '▶  Lancer le chrono');
                t.connect('activate', () => this._toggle());
                menu.addMenuItem(t);
                menu.addMenuItem(new PopupMenu.PopupSeparatorMenuItem());
                // partie travaillée : cours, CM, TD, projet…
                for (const p of parts) {
                    const item = new PopupMenu.PopupMenuItem(p);
                    item.setOrnament(p === st.part ? PopupMenu.Ornament.DOT : PopupMenu.Ornament.NONE);
                    item.connect('activate', () => this._write('part', p));
                    menu.addMenuItem(item);
                }
                if (parts.length)
                    menu.addMenuItem(new PopupMenu.PopupSeparatorMenuItem());
            }
            for (const m of subjects) {
                const item = new PopupMenu.PopupMenuItem(m);
                item.setOrnament(m === st.subject ? PopupMenu.Ornament.DOT : PopupMenu.Ornament.NONE);
                item.connect('activate', () => this._write('select', m));
                menu.addMenuItem(item);
            }
            if (subjects.length)
                menu.addMenuItem(new PopupMenu.PopupSeparatorMenuItem());
            const open = new PopupMenu.PopupMenuItem('Ouvrir Cydera');
            open.connect('activate', () => this._openApp());
            menu.addMenuItem(open);
        }
    }

    // Dépose une commande « select » (matière) ou « part » (partie) dont le contenu est `value`.
    _write(kind, value) {
        GLib.mkdir_with_parents(CMDS, 0o755);
        const name = `${Date.now()}-${GLib.random_int_range(0, 1000000)}`;
        const tmp = GLib.build_filenamev([CMDS, `${name}.tmp`]);
        GLib.file_set_contents(tmp, value);
        Gio.File.new_for_path(tmp).move(Gio.File.new_for_path(GLib.build_filenamev([CMDS, `${name}.${kind}`])),
            Gio.FileCopyFlags.OVERWRITE, null, null);
    }

    _toggle() {
        const st = this._state();
        if (!st || !st.subject) {
            this._openApp();
            return;
        }
        GLib.mkdir_with_parents(CMDS, 0o755);
        const ms = Date.now();
        const name = `${ms}-${GLib.random_int_range(0, 1000000)}`;
        const cmd = st.running ? 'pause' : 'start';
        const tmp = GLib.build_filenamev([CMDS, `${name}.tmp`]);
        // fichier temporaire puis renommage : l'appli ne lit jamais une commande à moitié écrite
        GLib.file_set_contents(tmp, '');
        Gio.File.new_for_path(tmp).move(Gio.File.new_for_path(GLib.build_filenamev([CMDS, `${name}.${cmd}`])),
            Gio.FileCopyFlags.OVERWRITE, null, null);
        this._update();
    }

    _openApp() {
        try {
            Gio.DesktopAppInfo.new('cydera.desktop')?.launch([], null);
        } catch (e) {
            console.error(`cydera-chrono : lancement impossible (${e.message})`);
        }
    }

    disable() {
        if (this._timer) {
            GLib.source_remove(this._timer);
            this._timer = null;
        }
        this._button?.destroy();
        this._button = null;
        this._icon = null;
        this._label = null;
    }
}
