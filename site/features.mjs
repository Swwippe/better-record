/**
 * What the app does, system by system: the only list of it, used by the site
 * and by the README (`node site/readme.mjs`). Each feature: its name in English
 * and in French, then Windows, Linux and macOS. `yes`, or a state and why.
 * Only say `yes` for what was seen working on that system.
 */
const yes = ["yes"];
/** Works, with something to know. */
const but = (en, fr) => ["but", en, fr];
/** Made, but not seen working on this system yet. */
const trying = (en, fr) => ["trying", en, fr];
const no = (en, fr) => ["no", en, fr];

const x11 = but("On X11", "Sous X11");
const permission = but("With a permission", "Avec une autorisation");
const untried = trying("Not tried yet", "Pas encore essayé");

export const groups = [
  {
    title: ["Record", "Filmer"],
    rows: [
      ["A whole screen", "Un écran entier", yes, yes, yes],
      ["A single window", "Une seule fenêtre", yes, but("On X11, being tried on Wayland", "Sous X11, en essai sous Wayland"), yes],
      ["Pictures of the screens and windows to choose from", "Aperçu des écrans et des fenêtres à choisir", yes, x11, but("macOS 14 or later", "macOS 14 ou plus")],
      ["Up to 60 images per second", "Jusqu'à 60 images par seconde", yes, yes, yes],
      ["Sound of the computer", "Son de l'ordinateur", yes, yes, yes],
      ["Microphone, on its own track", "Micro, sur sa propre piste", yes, trying("Tried with a virtual one", "Essayé avec un micro virtuel"), untried],
      ["Webcam, in its own file", "Webcam, dans son propre fichier", yes, trying("Tried with a virtual one", "Essayée avec une caméra virtuelle"), untried],
      ["Encoding by the graphics card", "Encodage par la carte graphique", yes, no("By the processor", "Par le processeur"), trying("Not on a virtual Mac", "Pas sur un Mac virtuel")],
      ["3-2-1 countdown", "Décompte 3-2-1", yes, yes, yes],
      ["Pause and stop bar", "Barre avec pause et stop", yes, but("In the desktop's panel with a single screen", "Dans la barre du bureau avec un seul écran"), but("Tried on a virtual Mac", "Essayée sur un Mac virtuel")],
      ["Start and stop with a shortcut, from any app", "Raccourci pour lancer et arrêter, depuis toute app", yes, trying("On X11; tried with a stand-in on Wayland", "Sur X11 ; essayé avec un faux bureau sous Wayland"), yes],
      ["Follows the mouse from one screen to another", "Suit la souris d'un écran à l'autre", yes, x11, trying("Made, needs two screens to try", "Fait, à essayer avec deux écrans")],
      ["Draw on the recording with Ctrl + Alt", "Dessiner sur l'enregistrement avec Ctrl + Alt", yes, but("On X11, seen in the video only", "Sous X11, visible dans la vidéo seulement"), yes],
      ["Recording kept after a crash", "Enregistrement gardé après un plantage", yes, yes, yes],
    ],
  },
  {
    title: ["Edit", "Monter"],
    rows: [
      ["Automatic zooms on your clicks", "Zooms automatiques sur tes clics", yes, but("On Wayland with a permission", "Sous Wayland, avec une autorisation"), yes],
      ["Automatic zooms on what you type", "Zooms automatiques sur ce que tu écris", yes, x11, permission],
      ["Round magnifier", "Loupe ronde", yes, yes, yes],
      ["3D tilt and motion blur", "Bascule 3D et flou de mouvement", yes, yes, yes],
      ["Smooth cursor, in several styles", "Curseur fluide, en plusieurs styles", yes, yes, yes],
      ["Click effects", "Effets de clic", yes, yes, yes],
      ["Backgrounds, rounded corners and shadows", "Fonds, coins arrondis et ombres", yes, yes, yes],
      ["Screen only: no background, no webcam", "Écran seul : sans fond ni webcam", yes, yes, yes],
      ["16:9, 1:1 and 9:16 formats", "Formats 16:9, 1:1 et 9:16", yes, yes, yes],
      ["Cuts, speed, undo and redo", "Coupes, vitesse, annuler et rétablir", yes, yes, yes],
      ["Blurred areas", "Zones floutées", yes, yes, yes],
      ["Private information found for you, to blur it", "Infos privées trouvées pour toi, à flouter", yes, but("After a 13 MB download", "Après un téléchargement de 13 Mo"), yes],
      ["Shortcuts shown in the video", "Raccourcis affichés dans la vidéo", yes, x11, permission],
      ["Webcam that places itself", "Webcam qui se place seule", yes, yes, yes],
      ["Noise removal and clearer voice", "Bruit de fond enlevé et voix plus claire", yes, yes, yes],
      ["Subtitles in about thirty languages", "Sous-titres dans une trentaine de langues", yes, yes, yes],
      ["Your own style, for every new recording", "Ton style, sur chaque nouvel enregistrement", yes, yes, yes],
    ],
  },
  {
    title: ["Export and share", "Exporter et partager"],
    rows: [
      ["MP4 in 1080p or 4K, 30 or 60 images per second", "MP4 en 1080p ou 4K, 30 ou 60 images par seconde", yes, yes, yes],
      ["Link from your own Dropbox", "Lien depuis ton propre Dropbox", yes, untried, untried],
      ["Link from your own Google Drive", "Lien depuis ton propre Google Drive", untried, untried, untried],
    ],
  },
  {
    title: ["The app", "L'app"],
    rows: [
      ["Six languages", "Six langues", yes, yes, yes],
      ["Installer", "Installateur", ["yes", ".exe", ".exe"], ["yes", ".deb, .rpm and AppImage", ".deb, .rpm et AppImage"], ["yes", ".dmg, Intel and Apple Silicon", ".dmg, Intel et Apple Silicon"]],
      ["Automatic updates", "Mises à jour automatiques", yes, untried, untried],
    ],
  },
];
