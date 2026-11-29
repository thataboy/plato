"""Builds article.epub, the synthetic Readeck-like fixture of reader_hub::position.

Usage: python3 make_article_epub.py article.epub
"""
import random, sys, zipfile

out = sys.argv[1]
rng = random.Random(42)
WORDS = ("lecture position page texte article serveur liseuse synchronisation fraction "
         "chapitre réseau écran paragraphe marge police document fichier version état "
         "hors-ligne reprise curseur lien liste code bloc").split()

def sentence(n):
    s = " ".join(rng.choice(WORDS) for _ in range(n))
    return s[0].upper() + s[1:] + "."

def para(n_sent):
    return " ".join(sentence(rng.randint(8, 16)) for _ in range(n_sent))

paras = []
for i in range(15):
    body = para(10)
    if i % 4 == 1:
        a, b = body.split(" ", 6)[:6], body.split(" ", 6)[6]
        body = " ".join(a) + " <em>mis en avant</em> " + b
    if i % 5 == 2:
        body = body.replace(".", " (voir <a href=\"https://example.org/\">la source</a>).", 1)
    if i == 3:
        body += " Q&amp;R&#8239;: l&#8217;exemple."
    paras.append(f"<p>{body}</p>")
    if i == 6:
        paras.append("<pre><code>fn main() {\n    println!(\"bonjour\");\n}\n</code></pre>")
    if i == 10:
        paras.append("<ul><li>Premier point<ul><li>Sous-point a</li><li>Sous-point b</li></ul></li><li>Second point</li></ul>")

xhtml = f"""<?xml version="1.0" encoding="UTF-8"?>

<!DOCTYPE html PUBLIC "-//W3C//DTD XHTML 1.1//EN"
  "http://www.w3.org/TR/xhtml11/DTD/xhtml11.dtd">
<html xmlns="http://www.w3.org/1999/xhtml" lang="fr">
<head>
  <title>Article synthétique</title>
  <style type="text/css">p {{ margin: 0 0 1em 0; }}</style>
</head>

<body>
<h1 class="title">Article synthétique pour les positions</h1><p class="desc">Un faux article Readeck pour les tests.</p><ul class="info">
  <li><strong>example.org</strong>
  </li><li>Publié le 29 novembre 2026</li><li><a href="https://example.org/">example.org</a></li><li>Environ 9 minutes de lecture</li></ul><main class="content"><section>{"".join(paras)}</section></main>
</body>
</html>
"""

container = """<?xml version="1.0" encoding="UTF-8" ?>
<container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container">
  <rootfiles>
    <rootfile full-path="OEBPS/content.opf" media-type="application/oebps-package+xml"/>
  </rootfiles>
</container>
"""

opf = """<?xml version="1.0" encoding="UTF-8"?>
<package version="2.0" xmlns="http://www.idpf.org/2007/opf" unique-identifier="BookID">
  <metadata xmlns:dc="http://purl.org/dc/elements/1.1/" xmlns:opf="http://www.idpf.org/2007/opf">
    <dc:identifier id="BookID" opf:scheme="UUID">urn:uuid:00000000-0000-0000-0000-000000000000</dc:identifier>
    <dc:language>fr</dc:language>
    <dc:title>Article synthétique</dc:title>
  </metadata>
  <manifest>
    <item id="page" href="article.html" media-type="application/xhtml+xml"/>
  </manifest>
  <spine>
    <itemref idref="page"/>
  </spine>
</package>
"""

with zipfile.ZipFile(out, "w") as z:
    z.writestr(zipfile.ZipInfo("mimetype", (1980, 1, 1, 0, 0, 0)), "application/epub+zip", zipfile.ZIP_STORED)
    for name, data in (("META-INF/container.xml", container), ("OEBPS/content.opf", opf), ("OEBPS/article.html", xhtml)):
        z.writestr(zipfile.ZipInfo(name, (1980, 1, 1, 0, 0, 0)), data, zipfile.ZIP_DEFLATED)
