const page = document.querySelector("#stats");
const api = "https://api.github.com/repos/blasteur1916/better-record";
const number = new Intl.NumberFormat(document.documentElement.lang);
const systems = [
  ["Windows", /\.exe$/],
  ["Linux", /\.(deb|rpm|AppImage)$/],
  ["macOS", /\.(dmg|app\.tar\.gz)$/],
];
const sum = (list) => list.reduce((a, b) => a + b, 0);
const count = (assets, wanted) => sum(assets.filter((a) => wanted.test(a.name)).map((a) => a.download_count));

function row(name, values) {
  const line = document.createElement("tr");
  line.append(...[name, ...values].map((text, i) => Object.assign(document.createElement(i ? "td" : "th"), { textContent: text })));
  return line;
}

try {
  const get = (address) =>
    fetch(address).then((r) => {
      if (!r.ok) throw new Error(String(r.status));
      return r.json();
    });
  const [project, releases] = await Promise.all([get(api), get(`${api}/releases?per_page=100`)]);
  const shown = releases.filter((r) => !r.draft);
  const all = shown.flatMap((r) => r.assets);
  const set = (name, value) => (page.querySelector(`[data-value=${name}]`).textContent = number.format(value));
  set("downloads", sum(systems.map(([, wanted]) => count(all, wanted))));
  set("checks", count(all, /^latest\.json$/));
  set("stars", project.stargazers_count);
  set("issues", project.open_issues_count);
  page.querySelector("tbody").replaceChildren(
    ...shown.map((r) => row(r.tag_name, systems.map(([, wanted]) => number.format(count(r.assets, wanted))))),
  );
  page.querySelector(shown.length ? ".note" : ".none").hidden = false;
  page.querySelector("table").hidden = shown.length === 0;
} catch {
  page.querySelector(".failed").hidden = false;
}
