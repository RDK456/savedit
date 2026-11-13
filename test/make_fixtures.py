"""Builds sample saves for every binary format, and verifies the edited outputs.
usage: python make_fixtures.py make <dir> | verify <dir>"""
import gzip, io, pickle, plistlib, struct, sys, zipfile, zlib, os


class RevertableDict(dict):
    pass


class Player(object):
    def __init__(self):
        self.name = 'Hero'
        self.gold = 1500
        self.big = 2 ** 70
        self.items = ['sword']


def renpy_data():
    p = Player()
    return ({'store.money': 1500, 'store.player': p, 'store.again': p, 'store.flags': RevertableDict(seen=True),
             'store.t': (1, 'x'), 'store.speed': 2.5}, None)


# ---- GVAS
def fs(s):
    b = s.encode() + b'\0'
    return struct.pack('<i', len(b)) + b


def prop(name, typ, body, header=b''):
    return fs(name) + fs(typ) + struct.pack('<ii', len(body), 0) + header + b'\0' + body


def gvas():
    item = lambda n, c: prop('Id', 'StrProperty', fs(n)) + prop('Count', 'IntProperty', struct.pack('<i', c)) + fs('None')
    elems = item('potion', 3) + item('ether', 1)
    arr_body = struct.pack('<i', 2) + fs('Items') + fs('StructProperty') + struct.pack('<ii', len(elems), 0) + fs('ItemData') + b'\0' * 16 + b'\0' + elems
    stats = prop('HP', 'IntProperty', struct.pack('<i', 100)) + prop('Title', 'StrProperty', fs('Knight')) + fs('None')
    return (b'GVAS' + struct.pack('<iiHHHI', 2, 522, 4, 27, 2, 0) + fs('++UE4+Release-4.27') + struct.pack('<ii', 3, 1) + b'\x11' * 16 + struct.pack('<i', 7)
            + fs('/Script/Game.MySave')
            + prop('Gold', 'IntProperty', struct.pack('<i', 1500))
            + prop('PlayerName', 'StrProperty', fs('Hero'))
            + fs('Flag') + fs('BoolProperty') + struct.pack('<ii', 0, 0) + b'\x01\0'
            + prop('Stats', 'StructProperty', stats, fs('PlayerStats') + b'\0' * 16)
            + prop('Pos', 'StructProperty', struct.pack('<fff', 1, 2, 3), fs('Vector') + b'\0' * 16)
            + prop('Names', 'ArrayProperty', struct.pack('<i', 2) + fs('a') + fs('b'), fs('StrProperty'))
            + prop('Map', 'MapProperty', struct.pack('<ii', 0, 1) + fs('k') + struct.pack('<i', 7), fs('StrProperty') + fs('IntProperty'))
            + prop('Inventory', 'ArrayProperty', arr_body, fs('StructProperty'))
            + fs('None') + b'\0\0\0\0')


def gvas_walk(b, o, end):
    """independent size-driven walk; returns dict of leaf values"""
    out = {}
    rd = lambda o: (struct.unpack_from('<i', b, o)[0], o + 4)

    def rs(o):
        n, o = rd(o)
        if n < 0:
            return b[o:o - 2 * n - 2].decode('utf-16-le'), o - 2 * n
        return b[o:o + n - 1].decode(), o + n

    while True:
        name, o = rs(o)
        if name == 'None':
            return out, o
        typ, o = rs(o)
        size, = struct.unpack_from('<i', b, o); o += 8
        if typ == 'BoolProperty':
            out[name] = b[o]; o += 2; continue
        if typ == 'StructProperty':
            sn, o = rs(o); o += 17
            if sn == 'PlayerStats':
                out[name], o2 = gvas_walk(b, o, o + size); assert o2 == o + size, 'struct size'
            o += size; continue
        if typ == 'ArrayProperty':
            it, o = rs(o); o += 1
            if it == 'StructProperty':
                p = o + 4; _, p = rs(p); _, p = rs(p); isz, = struct.unpack_from('<i', b, p); p += 8; _, p = rs(p); p += 17
                assert p + isz == o + size, 'array inner size'
                items = []
                for _ in range(struct.unpack_from('<i', b, o)[0]):
                    d, p = gvas_walk(b, p, None); items.append(d)
                out[name] = items
            o += size; continue
        if typ == 'MapProperty':
            o += size + len(fs('StrProperty')) * 2 + 1; continue
        o += 1
        if typ == 'IntProperty':
            out[name] = struct.unpack_from('<i', b, o)[0]
        elif typ == 'StrProperty':
            out[name] = rs(o)[0]
        o += size


# ---- Ruby Marshal (hand-built, mirrors Ruby's w_long)
def wl(x):
    if x == 0: return b'\0'
    if 0 < x < 123: return bytes([x + 5])
    if -124 < x < 0: return bytes([(x - 5) & 0xff])
    out = []
    for i in range(1, 5):
        out.append(x & 0xff); x >>= 8
        if x == 0: return bytes([i] + out)
        if x == -1: return bytes([(-i) & 0xff] + out)


def marshal(gold, name):
    nm = name.encode()
    sym = lambda s: b':' + wl(len(s)) + s.encode()
    d1 = (b'\x04\x08{' + wl(4)
          + sym('gold') + b'i' + wl(gold)
          + sym('name') + b'I"' + wl(len(nm)) + nm + wl(1) + sym('E') + b'T'
          + sym('list') + b'[' + wl(4) + b'i' + wl(1) + b'f' + wl(3) + b'2.5' + b'0' + b'T'
          + sym('obj') + b'o' + sym('Game_Party') + wl(2) + sym('@gold') + b'i' + wl(99999) + sym('@list') + b'@' + wl(2))
    d2 = b'\x04\x08[' + wl(2) + sym('gold') + b';' + wl(0)
    return d1 + d2


# ---- Pokémon Gen 3 (Emerald)
SIZES = {0: 3884, 4: 3848, 13: 2000}
KEY = 0x12345678


def checksum(sec, sid):
    s = sum(struct.unpack_from('<%dI' % (SIZES.get(sid, 3968) // 4), sec))
    s &= 0xffffffff
    return ((s >> 16) + (s & 0xffff)) & 0xffff


def gen3(money_a, money_b):
    buf = bytearray(0x20000)
    for base, idx, money in ((0, 5, money_a), (0xe000, 4, money_b)):
        for i in range(14):
            sid = (i + 3) % 14
            o = base + i * 0x1000
            if sid == 0:
                buf[o:o + 4] = bytes([0xbb, 0xcd, 0xc2, 0xff])
                struct.pack_into('<I', buf, o + 0xac, KEY)
            if sid == 1:
                struct.pack_into('<I', buf, o + 0x490, money ^ KEY)
                struct.pack_into('<HH', buf, o + 0x560, 13, 5 ^ (KEY & 0xffff))
            struct.pack_into('<HHII', buf, o + 0xff4, sid, 0, 0x08012025, idx)
            struct.pack_into('<H', buf, o + 0xff6, checksum(bytes(buf[o:o + 0x1000]), sid))
    return bytes(buf)


def gen3_read(b, base):
    secs = {struct.unpack_from('<H', b, base + i * 0x1000 + 0xff4)[0]: base + i * 0x1000 for i in range(14)}
    for sid, o in secs.items():
        assert struct.unpack_from('<H', b, o + 0xff6)[0] == checksum(b[o:o + 0x1000], sid), 'checksum %d' % sid
    o = secs[1]
    return struct.unpack_from('<I', b, o + 0x490)[0] ^ KEY, struct.unpack_from('<H', b, o + 0x562)[0] ^ (KEY & 0xffff)


# ---- QSP
qcode = lambda s: ''.join('￻' if c == '\x05' else chr((ord(c) - 5) & 0xffff) for c in s)
qdec = lambda s: ''.join('\x05' if c == '￻' else chr((ord(c) + 5) & 0xffff) for c in s)


def qsp(gold):
    lines = ['QSPSAVEDGAME5', '5.7.0'] + [qcode(x) for x in ['gold', str(gold), 'Привет']]
    return '\r\n'.join(lines).encode('utf-16')  # with BOM


def make(d):
    os.makedirs(d, exist_ok=True)
    w = lambda n, b: open(os.path.join(d, n), 'wb').write(b)
    z = io.BytesIO()
    with zipfile.ZipFile(z, 'w', zipfile.ZIP_DEFLATED) as zf:
        zf.writestr('log', pickle.dumps(renpy_data(), 2))
        zf.writestr('signatures', 'x')
        zf.writestr('renpy_version', '8.1.0')
    w('1-1-LT1.save', z.getvalue())
    w('p0.pkl', pickle.dumps(renpy_data(), 0))
    w('p5.pkl', pickle.dumps(renpy_data(), 5))
    w('persistent', zlib.compress(pickle.dumps({'_seen': RevertableDict(a=True), 'gold': 1500}, 2)))
    w('game.sav', gvas())
    w('Save01.rvdata2', marshal(1500, 'Hero'))
    w('pokemon.sav', gen3(1500, 7))
    w('qsp.sav', qsp(1500))
    pl = {'gold': 1500, 'name': 'Hero', 'music': True, 'vol': 0.5, 'items': ['sword', 'shield'], 'blob': b''}
    w('prefs.plist', plistlib.dumps(pl, fmt=plistlib.FMT_BINARY))
    w('prefsx.plist', plistlib.dumps(pl))


def verify(d):
    r = lambda n: open(os.path.join(d, n), 'rb').read()
    log = pickle.loads(zipfile.ZipFile(io.BytesIO(r('1-1-LT1.save'))).read('log'))[0]
    assert log['store.money'] == 999999 and log['store.player'].name == 'Héros the Great' and log['store.again'] is log['store.player'], log
    assert log['store.player'].big == 2 ** 70 + 1 and log['store.flags']['seen'] is False and log['store.speed'] == -0.75
    for n in ('p0.pkl', 'p5.pkl'):
        v = pickle.loads(r(n))[0]
        assert v['store.money'] == 2 ** 40 and v['store.player'].name == 'Zoë' * 100, (n, v)
    v = pickle.loads(zlib.decompress(r('persistent')))
    assert v['gold'] == 5, v
    g, _ = gvas_walk(r('game.sav'), len(gvas().split(b'/Script/Game.MySave\0')[0]) + len('/Script/Game.MySave\0'), None)
    assert g['Gold'] == 77 and g['PlayerName'] == 'Héroïne' and g['Stats']['Title'] == 'Grand Paladin' and g['Inventory'][1]['Id'] == 'mega ether' and g['Flag'] == 0, g
    assert r('Save01.rvdata2') == marshal(70000, 'Héros'), 'marshal bytes differ'
    b = r('pokemon.sav')
    assert gen3_read(b, 0x0000) == (999999, 99) and gen3_read(b, 0xe000)[0] == 7
    lines = r('qsp.sav').decode('utf-16').split('\r\n')
    assert lines[:2] == ['QSPSAVEDGAME5', '5.7.0'] and qdec(lines[3]) == '2000000' and qdec(lines[4]) == 'Привет', lines
    for n in ('prefs.plist', 'prefsx.plist'):
        v = plistlib.loads(r(n))
        assert v == {'gold': 99999, 'name': 'Héroïne', 'music': False, 'vol': 0.25, 'items': ['sword', 'mega shield'], 'blob': b''}, (n, v)
    print('python verify: all ok')


if __name__ == '__main__':
    {'make': make, 'verify': verify}[sys.argv[1]](sys.argv[2])
