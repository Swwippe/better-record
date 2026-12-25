/**
 * The guides: pages that answer a question people have, with or without
 * Better Record. Same rule as the rest of the site: only what is true, and
 * what the systems' own tools really do.
 *
 * Each part is a title, then paragraphs; a list is a set of steps. `[[words|address]]` is a link.
 */
export const guides = [
  {
    path: "guides/record-screen-windows/",
    icon: "windows",
    en: {
      title: "How to record your screen on Windows 10 and 11",
      short: "Record your screen on Windows",
      description: "Three free ways to record your screen on Windows: the Snipping Tool, Xbox Game Bar and Better Record. What each one does, and which to choose.",
      lead: "Windows can record your screen without installing anything. Here is what its own tools do well, where they stop, and when another app is worth it.",
      parts: [
        ["The quickest way: the Snipping Tool (Windows 11)", "Good for showing something short to a colleague. You record a part of the screen, and that is all: no zoom, and only simple trimming.",
          ["Press Windows + Shift + R.", "Draw a rectangle around what you want to show, then choose Start.", "Stop with the red square. The video opens, ready to save."]],
        ["Windows 10: Xbox Game Bar", "It was made for games, so it records one app at a time. It does not record the desktop or the File Explorer.",
          ["Open the app you want to record.", "Press Windows + Alt + R to start, and again to stop.", "Find the video in the Captures folder, inside Videos."]],
        ["For a demo or a tutorial: Better Record", "On a full screen, small buttons and text are hard to follow. Better Record notes where you click and type, and moves the picture closer by itself.",
          ["Open the app, choose New recording, then a screen or a window.", "Turn on the computer's sound, your microphone or your webcam if you need them.", "Record. Stop from the small bar, or with Ctrl + Shift + F9.", "The editor opens with the zooms already placed. Change what you like, then export."]],
        ["Which one should you choose?", "For a ten-second clip in a chat, the Snipping Tool is enough. For a video that other people will watch more than once, automatic zooms and a smooth cursor save you the editing. To stream live or mix many sources, look at OBS Studio, which is free and made for that."],
      ],
    },
    fr: {
      title: "Comment filmer son écran sur Windows 10 et 11",
      short: "Filmer son écran sur Windows",
      description: "Trois façons gratuites de filmer son écran sur Windows : l'Outil Capture, la Xbox Game Bar et Better Record. Ce que chacune fait, et laquelle choisir.",
      lead: "Windows sait filmer ton écran sans rien installer. Voici ce que ses outils font bien, là où ils s'arrêtent, et quand une autre app vaut le coup.",
      parts: [
        ["Le plus rapide : l'Outil Capture (Windows 11)", "Bien pour montrer un truc court à un collègue. Tu filmes une partie de l'écran, et c'est tout : pas de zoom, et une coupe toute simple.",
          ["Appuie sur Windows + Maj + R.", "Dessine un rectangle autour de ce que tu veux montrer, puis choisis Démarrer.", "Arrête avec le carré rouge. La vidéo s'ouvre, prête à être enregistrée."]],
        ["Windows 10 : la Xbox Game Bar", "Elle est faite pour les jeux, donc elle filme une seule app à la fois. Elle ne filme ni le bureau ni l'Explorateur de fichiers.",
          ["Ouvre l'app que tu veux filmer.", "Appuie sur Windows + Alt + R pour lancer, et encore une fois pour arrêter.", "Retrouve la vidéo dans le dossier Captures, dans Vidéos."]],
        ["Pour une démo ou un tuto : Better Record", "Sur un écran entier, les petits boutons et le texte sont durs à suivre. Better Record note où tu cliques et où tu écris, et rapproche l'image tout seul.",
          ["Ouvre l'app, choisis Nouvel enregistrement, puis un écran ou une fenêtre.", "Active le son de l'ordinateur, ton micro ou ta webcam si tu en as besoin.", "Filme. Arrête avec la petite barre, ou avec Ctrl + Maj + F9.", "L'éditeur s'ouvre avec les zooms déjà placés. Change ce que tu veux, puis exporte."]],
        ["Laquelle choisir ?", "Pour dix secondes dans une discussion, l'Outil Capture suffit. Pour une vidéo que d'autres vont regarder plusieurs fois, les zooms automatiques et le curseur fluide t'évitent le montage. Pour diffuser en direct ou mélanger plein de sources, regarde OBS Studio, gratuit et fait pour ça."],
      ],
    },
  },
  {
    path: "guides/record-screen-linux/",
    icon: "linux",
    en: {
      title: "How to record your screen on Linux (Wayland and X11)",
      short: "Record your screen on Linux",
      description: "Record your screen on Linux with GNOME, KDE Spectacle or Better Record, on Wayland or X11. Why some recorders show a black screen, and what to do.",
      lead: "On Linux, the right tool depends on your desktop, and on whether it runs Wayland or X11. Here is how to find out, and what works on each.",
      parts: [
        ["Wayland or X11?", "Open a terminal and type echo $XDG_SESSION_TYPE. The answer is wayland or x11. Most recent distributions use Wayland. There, an app cannot look at the screen by itself: your desktop asks you what to share. Older recorders do not know how to ask, and give a black picture."],
        ["GNOME: already there", "Good for a quick clip.",
          ["Press Print Screen and choose the camera, or press Ctrl + Alt + Shift + R.", "Choose an area or the whole screen, then start.", "Stop from the top bar. The video is in the Screencasts folder, inside Videos."]],
        ["KDE Plasma: Spectacle", "Spectacle takes screenshots, and records the screen too under Wayland. Open it, choose the recording tab, then a region, a window or a whole screen."],
        ["For a demo or a tutorial: Better Record", "It works on both. Under Wayland it goes through your desktop's own dialog. It then adds zooms where you click, a smooth cursor and a background.",
          ["Install the .deb, the .rpm, or the AppImage, which works on most distributions.", "Choose New recording. Under Wayland, your desktop asks what to share.", "Stop from the top panel, from the small bar, or with the shortcut."],
          "Good to know: Wayland does not tell apps about your clicks. To get automatic zooms there, your user needs to be allowed to read the mouse. The [[README|https://github.com/blasteur1916/better-record#good-to-know]] explains how, and what it means for your privacy."],
        ["What does not work yet", "The Linux version was tried on virtual desktops, not on every graphics card and distribution. The processor does the encoding for now. If something fails on yours, [[tell us|https://github.com/blasteur1916/better-record/issues/new?template=bug.yml]]."],
      ],
    },
    fr: {
      title: "Comment filmer son écran sur Linux (Wayland et X11)",
      short: "Filmer son écran sur Linux",
      description: "Filmer son écran sur Linux avec GNOME, Spectacle de KDE ou Better Record, sous Wayland ou X11. Pourquoi certains logiciels donnent un écran noir, et quoi faire.",
      lead: "Sur Linux, le bon outil dépend de ton bureau, et de Wayland ou X11. Voici comment le savoir, et ce qui marche sur chacun.",
      parts: [
        ["Wayland ou X11 ?", "Ouvre un terminal et tape echo $XDG_SESSION_TYPE. La réponse est wayland ou x11. La plupart des distributions récentes utilisent Wayland. Là, une app ne peut pas regarder l'écran toute seule : ton bureau te demande quoi partager. Les logiciels plus anciens ne savent pas demander, et donnent une image noire."],
        ["GNOME : c'est déjà là", "Bien pour une vidéo rapide.",
          ["Appuie sur Impr. écran et choisis la caméra, ou appuie sur Ctrl + Alt + Maj + R.", "Choisis une zone ou tout l'écran, puis lance.", "Arrête depuis la barre du haut. La vidéo est dans le dossier Screencasts, dans Vidéos."]],
        ["KDE Plasma : Spectacle", "Spectacle fait des captures, et filme aussi l'écran sous Wayland. Ouvre-le, choisis l'onglet d'enregistrement, puis une zone, une fenêtre ou un écran."],
        ["Pour une démo ou un tuto : Better Record", "Il marche sur les deux. Sous Wayland, il passe par la fenêtre de choix de ton bureau. Ensuite il ajoute les zooms là où tu cliques, un curseur fluide et un fond.",
          ["Installe le .deb, le .rpm, ou l'AppImage, qui marche sur la plupart des distributions.", "Choisis Nouvel enregistrement. Sous Wayland, ton bureau demande quoi partager.", "Arrête depuis le panneau du haut, la petite barre ou le raccourci."],
          "Bon à savoir : Wayland ne dit pas aux apps où tu cliques. Pour avoir les zooms automatiques, ton utilisateur doit avoir le droit de lire la souris. Le [[README|https://github.com/blasteur1916/better-record#good-to-know]] explique comment, et ce que ça change pour ta vie privée."],
        ["Ce qui ne marche pas encore", "La version Linux a été essayée sur des bureaux virtuels, pas sur toutes les cartes graphiques et distributions. Pour l'instant, c'est le processeur qui encode. Si ça coince chez toi, [[dis-le-nous|https://github.com/blasteur1916/better-record/issues/new?template=bug.yml]]."],
      ],
    },
  },
  {
    path: "guides/record-screen-mac/",
    icon: "mac",
    en: {
      title: "How to record your screen on a Mac",
      short: "Record your screen on a Mac",
      description: "Record your Mac's screen with Shift + Command + 5 or with Better Record. How to give the permission, and how to record the sound of the computer.",
      lead: "Your Mac has a good recorder built in. Its two limits: on most versions of macOS it leaves out the sound of the computer, and it does not zoom.",
      parts: [
        ["The built-in way", "It records the whole screen or a part of it, with your microphone if you want.",
          ["Press Shift + Command + 5.", "Choose the whole screen or a part of it. The microphone is under Options.", "Click Record, then stop from the menu bar. The video goes to your desktop."]],
        ["With the computer's sound and automatic zooms: Better Record", "It needs macOS 12.3 or later, on Intel or Apple Silicon. It records the computer's sound without installing anything else, and zooms on what you click.",
          ["Open the app and choose New recording.", "The first time, macOS asks if the app may record the screen. Allow it in System Settings, Privacy & Security, Screen & System Audio Recording, then open the app again.", "Choose a screen or a window, and record.", "The editor opens with the zooms in place. Export when you like the result."]],
        ["Why macOS blocks the app the first time", "The app is not signed by Apple, because that costs money every year. After the first try, go to System Settings, Privacy & Security, and choose Open Anyway. Only do this for an app you trust: this one's code is [[public|https://github.com/blasteur1916/better-record]]."],
        ["What we have not tried", "The Mac version runs on GitHub's Macs: recording, editing and exporting work there. A real webcam and a real microphone still have to be tried."],
      ],
    },
    fr: {
      title: "Comment filmer son écran sur Mac",
      short: "Filmer son écran sur Mac",
      description: "Filmer l'écran de son Mac avec Maj + Commande + 5 ou avec Better Record. Comment donner l'autorisation, et comment avoir le son de l'ordinateur.",
      lead: "Ton Mac a déjà un bon outil pour filmer. Ses deux limites : sur la plupart des versions de macOS, il laisse de côté le son de l'ordinateur, et il ne zoome pas.",
      parts: [
        ["Avec l'outil du Mac", "Il filme tout l'écran ou une partie, avec ton micro si tu veux.",
          ["Appuie sur Maj + Commande + 5.", "Choisis tout l'écran ou une partie. Le micro est dans Options.", "Clique sur Enregistrer, puis arrête depuis la barre des menus. La vidéo arrive sur ton bureau."]],
        ["Avec le son de l'ordinateur et les zooms automatiques : Better Record", "Il faut macOS 12.3 ou plus, sur Intel ou Apple Silicon. Il enregistre le son de l'ordinateur sans rien installer d'autre, et zoome sur tes clics.",
          ["Ouvre l'app et choisis Nouvel enregistrement.", "La première fois, macOS demande si l'app peut filmer l'écran. Autorise-la dans Réglages Système, Confidentialité et sécurité, Enregistrement de l'écran, puis rouvre l'app.", "Choisis un écran ou une fenêtre, et filme.", "L'éditeur s'ouvre avec les zooms en place. Exporte quand ça te plaît."]],
        ["Pourquoi macOS bloque l'app la première fois", "L'app n'est pas signée par Apple, parce que ça coûte de l'argent chaque année. Après le premier essai, va dans Réglages Système, Confidentialité et sécurité, et choisis Ouvrir quand même. Fais-le seulement pour une app en qui tu as confiance : le code de celle-ci est [[public|https://github.com/blasteur1916/better-record]]."],
        ["Ce qu'on n'a pas essayé", "La version Mac tourne sur les Macs de GitHub : filmer, monter et exporter y marchent. Il reste à essayer avec une vraie webcam et un vrai micro."],
      ],
    },
  },
  {
    path: "guides/automatic-zoom/",
    icon: "lens",
    video: "lens",
    en: {
      title: "Screen recording with automatic zoom: how it works",
      short: "Automatic zoom, explained",
      description: "Why zooming makes a screen recording easier to follow, how automatic zoom finds the right place, and how to adjust it in Better Record.",
      lead: "A screen is wide, and a video is often watched on a phone. Zooming on what matters is what makes a demo easy to follow. Doing it by hand takes time.",
      parts: [
        ["Zooming by hand", "In a video editor, each zoom needs a start, an end and a position. For a two-minute demo, that can be twenty zooms to place, and to move again when you cut something."],
        ["What automatic zoom does", "While you record, Better Record notes where the mouse clicks and where the text cursor is. It never notes what you type. Then it groups the moments that are close together, moves the picture there, follows the cursor, and comes back when nothing happens."],
        ["Adjust it in the editor", "Every zoom is a block on the timeline.",
          ["Drag its ends to make it shorter or longer.", "Change how close it gets, or fix it on one point.", "Switch to a round magnifier, which keeps the rest of the screen visible.", "Add your own with the Z key, or delete the ones you do not want."]],
        ["Three tips for a clear video", ["Move the mouse calmly, and leave it still while you speak.", "Record a window instead of the whole screen when you can.", "Keep a zoom long enough to read: about two seconds at least."]],
      ],
    },
    fr: {
      title: "Filmer son écran avec un zoom automatique : comment ça marche",
      short: "Le zoom automatique, expliqué",
      description: "Pourquoi zoomer rend une vidéo d'écran plus facile à suivre, comment le zoom automatique trouve le bon endroit, et comment le régler dans Better Record.",
      lead: "Un écran est large, et une vidéo se regarde souvent sur un téléphone. Zoomer sur l'important, c'est ce qui rend une démo facile à suivre. À la main, ça prend du temps.",
      parts: [
        ["Zoomer à la main", "Dans un logiciel de montage, chaque zoom demande un début, une fin et une position. Pour une démo de deux minutes, ça peut faire vingt zooms à placer, et à déplacer encore dès que tu coupes un passage."],
        ["Ce que fait le zoom automatique", "Pendant que tu filmes, Better Record note où la souris clique et où se trouve le curseur de texte. Il ne note jamais ce que tu écris. Ensuite il regroupe les moments proches, déplace l'image à cet endroit, suit le curseur, et revient quand il ne se passe plus rien."],
        ["Le régler dans l'éditeur", "Chaque zoom est un bloc sur la timeline.",
          ["Tire ses bords pour le raccourcir ou l'allonger.", "Change la force du zoom, ou fixe-le sur un point.", "Passe à la loupe ronde, qui laisse voir le reste de l'écran.", "Ajoute les tiens avec la touche Z, ou supprime ceux que tu ne veux pas."]],
        ["Trois conseils pour une vidéo claire", ["Bouge la souris calmement, et laisse-la immobile pendant que tu parles.", "Filme une fenêtre plutôt que tout l'écran quand tu peux.", "Garde un zoom assez longtemps pour lire : deux secondes au moins."]],
      ],
    },
  },
  {
    path: "guides/vertical-video/",
    icon: "tall",
    video: "tall",
    en: {
      title: "Turn a screen recording into a vertical video for TikTok, Shorts or Reels",
      short: "Make a vertical video",
      description: "How to turn a wide screen recording into a 9:16 vertical video that stays readable on a phone, without black bars and without filming again.",
      lead: "A screen is 16:9 and a phone is 9:16. Shrink one into the other and nobody can read it. The trick is to show only the part that matters, and to move with it.",
      parts: [
        ["Why simple cropping is not enough", "A 9:16 crop keeps about a third of the width of a 16:9 screen. If it does not move, the button you click is often outside. The picture has to follow the cursor."],
        ["With Better Record", "The same recording gives a wide and a vertical video, so there is no need to film twice.",
          ["Open your recording in the editor.", "Above the preview, choose 9:16.", "Turn on Fill: the picture covers the whole height and follows your cursor.", "Add subtitles: many people watch without sound.", "Export in 1080p, which gives 1080 by 1920 pixels."]],
        ["Get a better result", ["Make the window you film narrower before recording: less is lost.", "Make the text of the app or page bigger, at 125% or 150%.", "Show the result in the first two seconds, then explain."]],
      ],
    },
    fr: {
      title: "Transformer une vidéo d'écran en vidéo verticale pour TikTok, Shorts ou Reels",
      short: "Faire une vidéo verticale",
      description: "Comment passer d'une vidéo d'écran large à une vidéo verticale 9:16 lisible sur téléphone, sans bandes noires et sans filmer une deuxième fois.",
      lead: "Un écran est en 16:9 et un téléphone en 9:16. Si tu réduis l'un dans l'autre, on ne lit plus rien. L'astuce : ne montrer que la partie importante, et bouger avec elle.",
      parts: [
        ["Pourquoi recadrer ne suffit pas", "Un cadre 9:16 garde environ un tiers de la largeur d'un écran 16:9. S'il ne bouge pas, le bouton sur lequel tu cliques est souvent en dehors. L'image doit suivre le curseur."],
        ["Avec Better Record", "Le même enregistrement donne une vidéo large et une vidéo verticale : pas besoin de filmer deux fois.",
          ["Ouvre ton enregistrement dans l'éditeur.", "Au-dessus de l'aperçu, choisis 9:16.", "Active Remplir : l'image prend toute la hauteur et suit ton curseur.", "Ajoute des sous-titres : beaucoup de gens regardent sans le son.", "Exporte en 1080p, ce qui donne 1080 sur 1920 pixels."]],
        ["Pour un meilleur résultat", ["Rétrécis la fenêtre que tu filmes avant de commencer : on perd moins.", "Agrandis le texte de l'app ou de la page, à 125 % ou 150 %.", "Montre le résultat dans les deux premières secondes, puis explique."]],
      ],
    },
  },
];
