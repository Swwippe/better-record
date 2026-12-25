/** Privacy policy and terms of use. Every statement is checked against the code. */

/** Microsoft Clarity's project. Empty: the pages say and load nothing of it. */
export const clarity = process.env.SITE_CLARITY ?? "zxqbrgd3re";
const date = { en: "24 December 2026", fr: "24 décembre 2026" };
const issues = "https://github.com/blasteur1916/better-record/issues";
const limited = "https://developers.google.com/terms/api-services-user-data-policy";

/** `[title, ...paragraphs]`; a list is an array; `[[text, address]]` in a text is a link. */
export const pages = [
  {
    path: "privacy/",
    en: {
      title: "Privacy policy",
      description: "What Better Record keeps on your computer, when it goes online, and what it does with your Google Drive or Dropbox account.",
      lead: "Better Record has no server and no account. Your recordings stay on your computer, and the people who make the app never receive them.",
      date: date.en,
      parts: [
        [
          "Who this is about",
          "Better Record is a free, open-source app published by the GitHub account blasteur1916, called “we” here. This policy covers the app and this website.",
        ],
        [
          "What stays on your computer",
          "The app writes these on your disk. None of it is sent to us:",
          [
            "Your recordings: the picture of the screen or window you chose and, if you turn them on, the sound of the computer, your microphone and your webcam.",
            "Where the mouse went, its clicks, the shortcuts and special keys you pressed, and the place of the text cursor. This is what makes the automatic zooms. The text you type is not kept in this log.",
            "Your settings, small pictures of your recordings, and a log of technical errors.",
          ],
          "To erase them, delete the recordings in the app or their folder on the disk.",
        ],
        [
          "When the app goes online",
          [
            "To look for a new version, on GitHub. You can turn this off in the settings.",
            "To download the speech model from Hugging Face, the first time you make subtitles. The subtitles are then made on your computer: your voice is not sent.",
            "On Linux, to download the model that reads text from Hugging Face, the first time you look for private information. The search is then made on your computer: your recording is not sent.",
            "On Linux, to download its video codec from Cisco, once. You can turn it off in the settings, but the app then cannot record or export. OpenH264 Video Codec provided by Cisco Systems, Inc.",
            "To send a video to your own Google Drive or Dropbox account, only when you ask for it.",
          ],
          "As with any site, those services see your IP address. The app sends no statistics.",
        ],
        [
          "Your Google Drive account",
          "Connecting Google Drive is optional. When you do, the app asks for a single right, “drive.file”: it only gives access to the files the app itself created in your Drive.",
          [
            "What it is used for: sending the video you chose, and creating its sharing link.",
            "What it cannot do: see, change or delete your other files.",
            "What is kept: the key Google gives to the app, in the password store of your computer. We never receive it.",
            "Who it is shared with: nobody. The video goes straight from your computer to Google.",
          ],
          "A video shared with a link can be watched by anyone who has the link. Delete it in Google Drive to stop sharing it.",
          `The use of information received from Google APIs will adhere to the [[Google API Services User Data Policy|${limited}]], including the Limited Use requirements. It is not used for advertising, not sold, not read by people, and not used to train artificial intelligence.`,
        ],
        [
          "Your Dropbox account",
          "It works the same way. The app only has access to its own folder in your Dropbox. Its key stays in the password store of your computer.",
        ],
        [
          "Disconnecting an account",
          "In the app's settings, choose Disconnect. The key is erased from your computer and the app asks the service to cancel it. You can also remove the app's access from your [[Google account|https://myaccount.google.com/connections]] or your [[Dropbox account|https://www.dropbox.com/account/connected_apps]]. The videos already sent stay in your account until you delete them.",
        ],
        [
          "This website",
          (clarity ? "It has no advertising. " : "It has no cookies and no advertising. ") + "Its host, Cloudflare, handles the technical data needed to show it and protect it, such as your IP address. Cloudflare Web Analytics counts the visits (page, country, type of browser, site you come from, loading time) without cookies and without following you from one site to another. The page about downloads asks GitHub for its public numbers.",
          ...(clarity
            ? [
                "If you accept, and only then, the site also uses Microsoft Clarity to see how pages are used: clicks, scrolling and movements on the page, kept as heatmaps and replays of visits. Clarity places cookies and sends this data to Microsoft, which processes it under its own [[privacy statement|https://www.microsoft.com/privacy/privacystatement]]. We do not allow its use for advertising. If you refuse, nothing from Clarity is loaded. You can change your answer at any time with “Visit measurement” at the bottom of each page. Your answer is kept in your browser.",
              ]
            : []),
        ],
        ["Children", "We do not collect information about anyone, children included."],
        [
          "Changes and questions",
          `If this policy changes, the new version is published here with its date. For any question, [[open an issue on GitHub|${issues}]]. Issues are public: do not write anything private in them.`,
        ],
      ],
    },
    fr: {
      title: "Politique de confidentialité",
      description: "Ce que Better Record garde sur ton ordinateur, quand l'app va en ligne, et ce qu'elle fait de ton compte Google Drive ou Dropbox.",
      lead: "Better Record n'a ni serveur ni compte. Tes enregistrements restent sur ton ordinateur, et ceux qui font l'app ne les reçoivent jamais.",
      date: date.fr,
      parts: [
        [
          "De qui on parle",
          "Better Record est une app gratuite et open source, publiée par le compte GitHub blasteur1916 (« nous » dans cette page). Cette politique concerne l'app et ce site.",
        ],
        [
          "Ce qui reste sur ton ordinateur",
          "L'app écrit ceci sur ton disque. Rien ne nous est envoyé :",
          [
            "Tes enregistrements : l'image de l'écran ou de la fenêtre choisie et, si tu les actives, le son de l'ordinateur, ton micro et ta webcam.",
            "Le trajet de la souris, ses clics, les raccourcis et les touches spéciales, et la position du curseur de texte. C'est ce qui permet les zooms automatiques. Le texte que tu tapes n'est pas gardé dans ce journal.",
            "Tes réglages, de petites images de tes enregistrements et un journal des erreurs techniques.",
          ],
          "Pour les effacer, supprime les enregistrements dans l'app ou leur dossier sur le disque.",
        ],
        [
          "Quand l'app va en ligne",
          [
            "Pour chercher une nouvelle version, sur GitHub. Tu peux le désactiver dans les paramètres.",
            "Pour télécharger le modèle de reconnaissance vocale chez Hugging Face, la première fois que tu fais des sous-titres. Ils sont ensuite créés sur ton ordinateur : ta voix n'est pas envoyée.",
            "Sur Linux, pour télécharger chez Hugging Face le modèle qui lit le texte, la première fois que tu cherches des infos privées. La recherche se fait ensuite sur ton ordinateur : ton enregistrement n'est pas envoyé.",
            "Sur Linux, pour télécharger son codec vidéo chez Cisco, une seule fois. Tu peux le désactiver dans les paramètres, mais l'app ne peut alors plus filmer ni exporter. OpenH264 Video Codec provided by Cisco Systems, Inc.",
            "Pour envoyer une vidéo sur ton propre compte Google Drive ou Dropbox, seulement quand tu le demandes.",
          ],
          "Comme n'importe quel site, ces services voient ton adresse IP. L'app n'envoie aucune statistique.",
        ],
        [
          "Ton compte Google Drive",
          "Connecter Google Drive est facultatif. Si tu le fais, l'app demande un seul droit, « drive.file » : il ne donne accès qu'aux fichiers que l'app a elle-même créés dans ton Drive.",
          [
            "À quoi il sert : envoyer la vidéo que tu as choisie et créer son lien de partage.",
            "Ce qu'il ne permet pas : voir, modifier ou supprimer tes autres fichiers.",
            "Ce qui est gardé : la clé que Google donne à l'app, dans le coffre à mots de passe de ton ordinateur. Nous ne la recevons jamais.",
            "Avec qui c'est partagé : personne. La vidéo va directement de ton ordinateur à Google.",
          ],
          "Une vidéo partagée par lien peut être vue par toute personne qui a le lien. Supprime-la dans Google Drive pour arrêter le partage.",
          `L'utilisation des informations reçues des API Google respecte les [[règles de Google sur les données utilisateur|${limited}]], y compris les exigences d'utilisation limitée (« Limited Use »). Elles ne servent pas à la publicité, ne sont pas vendues, ne sont lues par personne et n'entraînent aucune intelligence artificielle.`,
        ],
        [
          "Ton compte Dropbox",
          "C'est le même principe. L'app n'a accès qu'à son propre dossier dans ton Dropbox. Sa clé reste dans le coffre à mots de passe de ton ordinateur.",
        ],
        [
          "Déconnecter un compte",
          "Dans les paramètres de l'app, choisis Déconnecter. La clé est effacée de ton ordinateur et l'app demande au service de l'annuler. Tu peux aussi retirer l'accès de l'app depuis ton [[compte Google|https://myaccount.google.com/connections]] ou ton [[compte Dropbox|https://www.dropbox.com/account/connected_apps]]. Les vidéos déjà envoyées restent sur ton compte jusqu'à ce que tu les supprimes.",
        ],
        [
          "Ce site",
          (clarity ? "Il n'a pas de publicité. " : "Il n'a ni cookie ni publicité. ") + "Son hébergeur, Cloudflare, traite les données techniques nécessaires pour l'afficher et le protéger, comme ton adresse IP. Cloudflare Web Analytics compte les visites (page, pays, type de navigateur, site d'où tu viens, temps de chargement) sans cookie et sans te suivre d'un site à l'autre. La page des téléchargements demande à GitHub ses chiffres publics.",
          ...(clarity
            ? [
                "Si tu acceptes, et seulement dans ce cas, le site utilise aussi Microsoft Clarity pour voir comment les pages sont utilisées : clics, défilement et mouvements sur la page, gardés sous forme de cartes et de relectures de visites. Clarity dépose des cookies et envoie ces données à Microsoft, qui les traite selon sa propre [[déclaration de confidentialité|https://www.microsoft.com/privacy/privacystatement]]. Nous n'autorisons pas leur usage pour la publicité. Si tu refuses, rien de Clarity n'est chargé. Tu peux changer d'avis à tout moment avec « Mesure des visites » en bas de chaque page. Ta réponse est gardée dans ton navigateur.",
              ]
            : []),
        ],
        ["Enfants", "Nous ne collectons d'informations sur personne, enfants compris."],
        [
          "Changements et questions",
          `Si cette politique change, la nouvelle version est publiée ici avec sa date. Pour toute question, [[ouvre un ticket sur GitHub|${issues}]]. Les tickets sont publics : n'y écris rien de privé.`,
        ],
      ],
    },
  },
  {
    path: "terms/",
    en: {
      title: "Terms of use",
      description: "The rules for using Better Record, a free and open-source screen recorder.",
      lead: "Better Record is free and open source. Use it as you like, respect other people, and keep a copy of what matters to you.",
      date: date.en,
      parts: [
        [
          "The app and its licence",
          "Better Record is free, for personal and professional use. Its code is under the MIT or Apache 2.0 licence, at your choice: you may use, change and share it under their conditions. If these terms and the licence disagree about the code, the licence applies.",
        ],
        [
          "Your videos are yours",
          "We claim no right over what you record or export, and we never receive it.",
        ],
        [
          "What you are responsible for",
          [
            "Having the agreement of the people you film or whose voice you record, when the law asks for it.",
            "Having the right to record and share what appears on your screen.",
            "Checking a video before you share it: anyone who has its link can watch it.",
          ],
        ],
        [
          "Google Drive and Dropbox",
          "Sending a video to your account is optional, and follows the terms of that service. Better Record is not made, sponsored or approved by Google or Dropbox.",
        ],
        [
          "No warranty",
          "The app is young and provided as is, without warranty. A bug may spoil a recording: keep a copy of the ones that matter. As far as the law allows, its authors are not liable for damage caused by its use. This does not remove the rights the law gives you as a consumer.",
        ],
        [
          "Changes and questions",
          `If these terms change, the new version is published here with its date. For any question, [[open an issue on GitHub|${issues}]].`,
        ],
      ],
    },
    fr: {
      title: "Conditions d'utilisation",
      description: "Les règles pour utiliser Better Record, un enregistreur d'écran gratuit et open source.",
      lead: "Better Record est gratuit et open source. Utilise-le comme tu veux, respecte les autres, et garde une copie de ce qui compte.",
      date: date.fr,
      parts: [
        [
          "L'app et sa licence",
          "Better Record est gratuit, pour un usage personnel ou professionnel. Son code est sous licence MIT ou Apache 2.0, au choix : tu peux l'utiliser, le modifier et le partager selon leurs conditions. Si cette page et la licence se contredisent au sujet du code, c'est la licence qui s'applique.",
        ],
        [
          "Tes vidéos sont à toi",
          "Nous ne réclamons aucun droit sur ce que tu filmes ou exportes, et nous ne le recevons jamais.",
        ],
        [
          "Ce dont tu es responsable",
          [
            "Avoir l'accord des personnes que tu filmes ou dont tu enregistres la voix, quand la loi le demande.",
            "Avoir le droit de filmer et de partager ce qui apparaît sur ton écran.",
            "Vérifier une vidéo avant de la partager : toute personne qui a son lien peut la voir.",
          ],
        ],
        [
          "Google Drive et Dropbox",
          "Envoyer une vidéo sur ton compte est facultatif, et suit les conditions de ce service. Better Record n'est ni fait, ni sponsorisé, ni approuvé par Google ou Dropbox.",
        ],
        [
          "Sans garantie",
          "L'app est jeune et fournie telle quelle, sans garantie. Un bug peut abîmer un enregistrement : garde une copie de ceux qui comptent. Dans les limites de la loi, ses auteurs ne sont pas responsables des dommages causés par son utilisation. Cela n'enlève rien aux droits que la loi te donne en tant que consommateur.",
        ],
        [
          "Changements et questions",
          `Si ces conditions changent, la nouvelle version est publiée ici avec sa date. Pour toute question, [[ouvre un ticket sur GitHub|${issues}]].`,
        ],
      ],
    },
  },
];
