"""Rebuilds assets/genres.bin: which genres each artist on Spotify plays, from Wikidata (CC0).

    python tools/genres.py [CACHE_DIR]

The table is public knowledge about artists, built once and shipped inside the app, so finding the
genre of a liked song never sends anything about the listener anywhere. Nothing here is needed to
build Dashify. Each entry is 8 bytes, little endian: FNV-1a (32 bit) of the artist's Spotify id,
then one bit per genre in GENRES. Entries are sorted by hash.
"""
import collections, csv, io, pathlib, re, struct, sys, urllib.parse, urllib.request
from concurrent.futures import ThreadPoolExecutor

# The order is the bit order; src/genre.rs has the same list.
GENRES = ["Pop", "Rock", "Hip-hop", "R&B", "Indie", "Alternative", "Electronic", "House", "Techno", "Drum & bass", "Metal", "Punk",
          "Jazz", "Blues", "Classical", "Folk", "Country", "Latin", "Reggae", "Afro", "K-pop", "J-pop", "C-pop", "South Asian",
          "Funk & disco", "Ambient", "Soundtracks", "Christian", "World", "Experimental", "Children's"]

# Every rule that matches a Wikidata genre's name adds its genres.
RULES = [
    ("Pop", r"pop\b(?!-punk| punk)|schlager|chanson\b|adult contemporary|easy listening|\bballad|bubblegum|estrada|middle of the road|beat music|singer-songwriter|original pilipino|dansband", r"\b[kjc]-pop|mandopop|cantopop|britpop|hip|\brap"),
    ("Rock", r"rock|grunge|shoegaze|britpop|surf music|merseybeat|beat music|visual kei|new wave|post-punk|punk|\bemo\b|jangle pop|power pop|psychedelia|proto-punk|neue deutsche welle", r"rocksteady|lovers rock|punk rap|synth-punk"),
    ("Hip-hop", r"hip.?hop|\brap\b|rapping|rapcore|\btrap\b|\bdrill\b|grime|g-funk|crunk|horrorcore|boom bap|phonk|dirty south|hyphy|turntabl|nerdcore|nederhop|^rage$", r"trap metal|edm trap"),
    ("R&B", r"r&b|rhythm and blues|\bsoul\b|new jack swing|urban contemporary|quiet storm|doo-wop", None),
    ("Indie", r"\bindie|shoegaze|dream pop|bedroom pop|\blo-fi\b|jangle pop|twee pop|slowcore|britpop|midwest emo", r"hip"),
    ("Alternative", r"alternative (rock|pop|metal|music|dance)|grunge|shoegaze|post-rock|new wave|post-punk|britpop|\bemo\b|gothic rock|noise rock|math rock|dark wave|ethereal wave|art rock|coldwave|no wave|neue deutsche welle", None),
    ("Electronic", r"electro(?!acoustic)|\bedm\b|\bhouse\b|techno|trance|dubstep|drum and bass|\bjungle\b|breakbeat|breakcore|synth|intelligent dance|eurodance|eurodisco|\bdance (music|pop)|dance-(pop|punk)|alternative dance|hardstyle|gabber|downtempo|trip hop|chiptune|future bass|chillwave|vaporwave|hyperpop|glitch|nu-disco|italo disco|big beat|industrial music|hi-nrg|freestyle music|amapiano|moombahton|uk garage|happy hardcore|folktronica|indietronica|ambient music|gqom|rave music|hard dance", r"folk dance"),
    ("House", r"(?<!witch )\bhouse\b|amapiano", None),
    ("Techno", r"\btechno\b|trance", None),
    ("Drum & bass", r"drum and bass|\bjungle\b|neurofunk|liquid funk|breakcore", None),
    ("Metal", r"metal|deathcore|grindcore|djent|neue deutsche h|mathcore|thrash|death-doom", None),
    ("Punk", r"punk|(?<!happy )\bhardcore\b(?! hip| techno)|post-hardcore|\boi!|screamo|\bemo\b|queercore|riot grrrl", r"synth-punk|proto-punk|punk rap|emo rap"),
    ("Jazz", r"\bjazz\b|bebop|hard bop|post-bop|\bswing\b|big band|ragtime|dixieland", r"\brap|new jack"),
    ("Blues", r"(?<!and )\bblues\b", None),
    ("Classical", r"classical|\bopera\b|\boperetta|symphony|symphonic music|baroque music|chamber music|orchestra|choral|early music|romantic music|art music|minimalist music|concerto|sonata|renaissance music|medieval music|\blied\b|liturgical|zarzuela|^ballet$", r"metal|indian|hindustani|carnatic|rock opera|soap|dark wave|ottoman|persian|turkish"),
    ("Folk", r"folk|americana|singer-songwriter|celtic|bluegrass|bard song|acoustic music|roots music", r"metal|turbo-folk|chalga|folklore"),
    ("Country", r"\bcountry\b|americana|bluegrass|honky-?tonk|red dirt|western swing", None),
    ("Latin", r"latin\b|reggaeton|salsa|bachata|cumbia|samba|sertanejo|merengue|tango|bolero|mariachi|ranchera|norte[nñ]|regional mexican|corrido|tejano|vallenato|funk carioca|m[uú]sica popular brasileira|bossa nova|\bforr|pagode|\bax[eé]\b|urbano|dembow|flamenco|rock en espa|huayno|andean|rumba|son cubano|mambo|nueva canci|trova|choro|huapango|\bbrega|duranguense|\bgrupera|banda music|tropical music", None),
    ("Reggae", r"reggae(?!ton)|\bska\b|dancehall|\bdub\b|rocksteady|ragga|lovers rock", None),
    ("Afro", r"afro(?!-cuban)|highlife|hiplife|amapiano|african|music of africa|kwaito|gqom|soukous|\bj[uù]j[uú] music|mbalax|kuduro|kizomba|bongo flava|fuji music|rumba congolaise", r"african.american"),
    ("K-pop", r"\bk-pop|korean|\btrot\b|k-indie", None),
    ("J-pop", r"\bj-pop|japanese (rock|pop|hip|r&b|music)|kay[oō]ky|city pop|\benka\b|anime song|anison|shibuya|visual kei|j-rock|vocaloid", None),
    ("C-pop", r"mandopop|cantopop|\bc-pop|hokkien|gufeng", None),
    ("South Asian", r"indian|filmi|bollywood|bhangra|hindustani|carnatic|ghazal|qawwali|\bdesi\b|punjabi|bhajan|indi-pop|rabindra|baul|sufi", r"native|american"),
    ("Funk & disco", r"(?<!g-)\bfunk\b(?! carioca| metal)|disco|boogie", r"boogie-woogie"),
    ("Ambient", r"ambient|new.age|drone music|downtempo|chillout|chill-out|space music", r"black metal"),
    ("Soundtracks", r"film score|film music|soundtrack|video game music|musical play|musical theat|show tune|incidental music", r"indian"),
    ("Christian", r"gospel|christian|worship|hymn|spirituals", None),
    ("World", r"world music|^music of |arab|khaliji|mizrahi|\bra[iï]\b|turkish|arabesque|persian|greek|laïko|éntekhno|rebetiko|balkan|chalga|turbo-folk|narodnozabavna|volksmusik|fado|klezmer|hasidic|polka|romani|gypsy|dangdut|zouk|\bsoca\b|calypso|hawaiian|joik|throat|nasheed|byzantine|sardana|kompa|konpa|islamic music", r"jazz"),
    ("Experimental", r"experimental|avant-garde|avant-pop|noise music|free improvisation|sound art|musique concr|electroacoustic|drone music", None),
    ("Children's", r"children", None),
]
# For artists without any genre, what they do for a living.
JOBS = {"Q2252262": "Hip-hop", "Q130857": "Electronic", "Q15981151": "Jazz", "Q2865819": "Classical", "Q21680663": "Classical", "Q1415090": "Soundtracks", "Q5741069": "Rock"}

BIT = {g: 1 << i for i, g in enumerate(GENRES)}
RULES = [(BIT[g], re.compile(yes), re.compile(no) if no else None) for g, yes, no in RULES]


def families(name):
    name, bits = name.lower(), 0
    for bit, yes, no in RULES:
        if yes.search(name) and not (no and no.search(name)):
            bits |= bit
    return bits


def ask(query, cache=None):
    """Rows of a Wikidata query, with entity links cut down to their ids."""
    if cache and cache.exists():
        text = cache.read_text("utf-8")
    else:
        req = urllib.request.Request("https://query.wikidata.org/sparql", urllib.parse.urlencode({"query": query}).encode(),
                                     {"User-Agent": "genre-table-builder/1.0", "Accept": "text/csv"})
        text = urllib.request.urlopen(req, timeout=60).read().decode()
        if cache:
            cache.write_text(text, "utf-8", newline="")
    return [[v.rsplit("/", 1)[-1] for v in row] for row in csv.reader(io.StringIO(text))][1:]


def fnv(s):
    h = 0x811C9DC5
    for b in s.encode():
        h = (h ^ b) * 0x01000193 & 0xFFFFFFFF
    return h


def main():
    cache = pathlib.Path(sys.argv[1]) if len(sys.argv) > 1 else None
    if cache:
        cache.mkdir(parents=True, exist_ok=True)
    at = lambda n: cache and cache / f"{n}.csv"
    direct = ask("SELECT ?s ?g WHERE { ?a wdt:P1902 ?s ; wdt:P136 ?g }", at("direct"))
    works = ask("SELECT ?s ?g (COUNT(*) AS ?n) WHERE { ?a wdt:P1902 ?s . FILTER NOT EXISTS { ?a wdt:P136 ?x } ?w wdt:P175 ?a ; wdt:P136 ?g } GROUP BY ?s ?g", at("works"))
    jobs = ask("SELECT ?s ?o WHERE { VALUES ?o { %s } { ?a wdt:P106 ?o } UNION { ?a wdt:P31 ?o } ?a wdt:P1902 ?s . FILTER NOT EXISTS { ?a wdt:P136 ?x } }" % " ".join("wd:" + j for j in JOBS), at("jobs"))

    ids = sorted({r[1] for r in direct + works if re.fullmatch(r"Q\d+", r[1])})
    batches = [ids[i:i + 400] for i in range(0, len(ids), 400)]
    names = lambda i: ask('SELECT ?g ?l WHERE { VALUES ?g { %s } ?g rdfs:label ?l FILTER(LANG(?l) IN ("en", "mul")) }' % " ".join("wd:" + g for g in batches[i]), at(f"names{i}"))
    with ThreadPoolExecutor(3) as pool:
        label = dict(r for rows in pool.map(names, range(len(batches))) for r in rows)
    bits = {g: families(label.get(g, "")) for g in ids}

    table = collections.defaultdict(int)
    for artist, genre in direct:
        table[artist] |= bits.get(genre, 0)
    # From their songs and albums, only what comes up often enough to describe the artist.
    by_artist = collections.defaultdict(collections.Counter)
    for artist, genre, n in works:
        for i in range(len(GENRES)):
            if bits.get(genre, 0) >> i & 1:
                by_artist[artist][i] += int(n)
    for artist, c in by_artist.items():
        top = max(c.values())
        table[artist] |= sum(1 << i for i, n in c.items() if n * 3 >= top)
    for artist, job in jobs:
        if not table[artist]:
            table[artist] |= BIT[JOBS[job]]

    packed = collections.defaultdict(int)
    for artist, b in table.items():
        if b:
            packed[fnv(artist)] |= b
    out = pathlib.Path(__file__).resolve().parent.parent / "assets" / "genres.bin"
    out.write_bytes(b"".join(struct.pack("<II", h, packed[h]) for h in sorted(packed)))

    seen = collections.Counter(g for _, g in direct)
    lost = [(label.get(g, g), n) for g, n in seen.most_common() if not bits.get(g)]
    print(f"{len(packed)} artists, {out.stat().st_size} bytes; {sum(n for _, n in lost) / len(direct):.1%} of genre notes unused")
    print("most common unused:", ", ".join(f"{l} {n}" for l, n in lost[:60]))
    count = collections.Counter(g for b in packed.values() for g in GENRES if b & BIT[g])
    print("artists per genre:", ", ".join(f"{g} {count[g]}" for g in GENRES))
    return table, label, bits


if __name__ == "__main__":
    sys.stdout.reconfigure(encoding="utf-8")
    main()
