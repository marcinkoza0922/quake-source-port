"""Build the powerwasher: mesh (model.mdl.zlib) and skin (texture.rgb.zlib).

python3 tools/build_washer.py [assets/washer] [--seed 1]
    [--palette gfx/palette.lmp] [--preview atlas.png]

No source model: everything is computed here. A yellow spray gun with a
rubber pistol grip and a long trigger lever carries a strapped copper
pressure tank on its back: a gauge on the tank's rear dome faces the player,
a blue sight glass on its left shows the water, a relief valve with a red
pull ring sits on its upper left, and a brass elbow feeds the gun. A twin steel lance
with a ribbed rubber fore-grip runs forward to a brass quick coupler and a
turbo nozzle with a red tip. A braided hose leaves the grip's swivel.

The skin is painted per texel from the model-space position, the face normal
and the part, like tools/build_stickybomb.py (whose mesh helpers this uses):
ray-cast occlusion, worn outer edges, rivets, seams, verdigris round the
copper's fittings, wet steel towards the nozzle. Texels are exact
non-fullbright palette colours.

Units are Quake units: X forward (nozzle), Y left, Z up, the lance axis at
y = z = 0. The nozzle's orifice is at (NOZZLE, 0, 0); src/addons/water_fx.rs
starts the jet there (MUZZLE).
"""
import argparse
import json
import os
from pathlib import Path
import sys
import zlib

import numpy as np

# tools/* are Cargo workspace members: a tools/__pycache__ would break cargo
sys.dont_write_bytecode = True
from build_boomerang import dots, every, write_mdl  # noqa: E402
from build_stickybomb import X, Y, Z, Mesh, line, occlusion, octagon, unit  # noqa: E402
from clean_toy_texture import ROOT, fill_gaps, palette_from_pak, rasterise, srgb_to_oklab  # noqa: E402
from paint_toy_texture import cells, seg_dist, sharp_edges, speckle  # noqa: E402
from toy_wear import fbm, scratches, smoothstep  # noqa: E402

SIZE = 512
NOZZLE = 27.0                     # the orifice, on the lance axis
TANK_R, TANK_X = 3.0, (-15.6, -1.0)
TANK = np.array([sum(TANK_X) / 2, 0.0, 5.2])  # tank axis centre
BANDS = (-12.6, -4.0)
VALVE_AT = TANK + [3.3, 0, 0]
VALVE_D = unit([0, 0.48, 0.88])     # up and to the left
PLATE_TA = -0.8                     # the warning plate, radians right of the top
GAUGE_AT = np.array([-15.2, 0.0, 7.0])
GAUGE_N = unit([-1.0, 0.0, 1.25])
GLASS_Y, GLASS_Z, GLASS_R = 2.55, 6.9, 0.55
# palette ramp, lightness (OKLab L), mottle, wear on outer edges
MATERIALS = {
    'yellow': (12, 0.60, 0.020, 0.10), 'steel': (0, 0.33, 0.020, 0.12), 'dark': (0, 0.225, 0.016, 0.10),
    'copper': (7, 0.38, 0.024, 0.10), 'brass': (1, 0.43, 0.020, 0.12), 'rubber': (0, 0.16, 0.010, 0.04),
    'red': (4, 0.25, 0.022, 0.0), 'face': (10, 0.70, 0.01, 0.0), 'glass': (2, 0.40, 0.010, 0.0),
    'water': (13, 0.40, 0.012, 0.0), 'patina': (11, 0.40, 0.025, 0.0), 'rust': (6, 0.28, 0.02, 0.0),
    'hose': (0, 0.19, 0.012, 0.03),
}


def bezier(pts, n):
    t = np.linspace(0, 1, n)[:, None]
    b = [np.asarray(q, float) for q in pts]
    return (1 - t) ** 3 * b[0] + 3 * (1 - t) ** 2 * t * b[1] + 3 * (1 - t) * t ** 2 * b[2] + t ** 3 * b[3]


def hexagon(r, rot=0.0):
    a = np.radians(np.arange(6) * 60 + rot)
    return list(zip(r * np.cos(a), r * np.sin(a)))


def dome(x0, x1, r, head=0.6, n=6):
    """A tank profile from x0 to x1: elliptic heads `head` of the radius deep."""
    a = np.linspace(0, np.pi / 2, n)
    rear = [(x0 + head * r * (1 - np.cos(t)), r * np.sin(t)) for t in a]
    return rear + [(x0 + x1 - u, v) for u, v in rear[::-1]]


def build_mesh():
    m = Mesh()
    # gun body: a moulded housing, the lance's swivel collar and nut
    m.prism('body', octagon(1.75, -2.7, 1.9, 0.6), 'x', -13.0, -2.2, 0.35)
    m.prism('cap', octagon(1.35, -2.2, 1.5, 0.45), 'x', -14.0, -12.8, 0.25)
    m.lathe('collar', [(-2.6, 0), (-2.6, 1.55), (-2.2, 1.75), (-0.9, 1.75), (-0.6, 1.4), (-0.6, 0)], seg=14)
    m.prism('nut', hexagon(1.2, 30), 'x', -0.7, 0.8, 0.15)
    # pistol grip, its swivel and the long trigger lever with a lock
    m.prism('grip', [(-9.6, -2.3), (-12.5, -2.3), (-14.6, -9.9), (-11.7, -10.5)], 'y', -1.2, 1.2, 0.45, 0.7)
    m.prism('lever', [(-6.6, -2.6), (-8.0, -2.6), (-9.9, -9.4), (-9.0, -9.6)], 'y', -0.75, 0.75, 0.2, 0.8)
    m.prism('lock', [(-6.3, -2.2), (-5.0, -2.2), (-5.0, -3.4), (-6.0, -3.6)], 'y', -0.35, 0.35, 0.1)
    m.prism('bridge', [(-5.8, -2.6), (-3.2, -2.6), (-3.6, -3.8), (-5.4, -3.8)], 'y', -0.9, 0.9, 0.2)
    swivel = np.array([-13.3, 0.0, -10.6])
    m.lathe('swivel', [(-0.6, 0), (-0.6, 1.25), (0.4, 1.25), (0.6, 1.0), (1.4, 0.95), (1.5, 0.8), (1.5, 0)],
            swivel, unit([-0.3, 0, -1]), 10)
    m.tube('hose', bezier([swivel + [-0.5, 0, -1.5], [-15.0, 0.0, -14.5], [-19.0, 2.0, -15.0], [-26.0, 3.5, -12.0]], 12), 0.72, 8, 0.8)
    # tank: domed copper shell, two straps on saddles
    m.lathe('tank', dome(*TANK_X, TANK_R), (0, 0, TANK[2]), seg=18, sharp=60)
    for bx in BANDS:
        m.lathe('band', [(bx - 0.55, TANK_R - 0.02), (bx - 0.45, TANK_R + 0.18), (bx + 0.45, TANK_R + 0.18), (bx + 0.55, TANK_R - 0.02)],
                (0, 0, TANK[2]), seg=18)
        m.prism('saddle', [(bx - 0.6, 1.4), (bx + 0.6, 1.4), (bx + 0.6, 2.6), (bx - 0.6, 2.6)], 'y', -1.4, 1.4, 0.15)
        m.prism('lug', [(-0.45, TANK[2] + 2.4), (0.45, TANK[2] + 2.4), (0.45, TANK[2] + 3.35), (-0.45, TANK[2] + 3.35)], 'x', bx - 0.7, bx + 0.7, 0.12)
    # gauge on the rear head, facing the player
    m.lathe('stem', [(-0.6, 0.38), (0.5, 0.38), (0.5, 0)], GAUGE_AT, GAUGE_N, 8)
    m.lathe('gauge', [(0.4, 0), (0.4, 1.8), (0.6, 2.0), (1.3, 2.0), (1.5, 1.8), (1.55, 1.6), (1.43, 1.55), (1.37, 0)],
            GAUGE_AT, GAUGE_N, 16, density=1.9)
    # sight glass on the left: a tube between two brass fittings
    for gx, sgn in ((-12.0, 1), (-3.4, -1)):
        m.lathe('fitting', [(-0.55 * sgn, 0), (-0.55 * sgn, 0.78), (0.55 * sgn, 0.78), (0.55 * sgn, 0)], (gx, GLASS_Y, GLASS_Z), seg=6)
        arm = np.array([gx, GLASS_Y, GLASS_Z])
        m.tube('fitting', [arm, arm + 0.5 * (TANK + [gx - TANK[0], 0, 0] - arm)], 0.38, 6)
    m.lathe('glass', [(-11.75, 0), (-11.75, GLASS_R), (-3.65, GLASS_R), (-3.65, 0)], (0, GLASS_Y, GLASS_Z), seg=10, density=1.4)
    for gx in (-9.5, -6.0):
        m.lathe('guardring', [(gx - 0.2, GLASS_R + 0.02), (gx - 0.15, GLASS_R + 0.17), (gx + 0.15, GLASS_R + 0.17), (gx + 0.2, GLASS_R + 0.02)],
                (0, GLASS_Y, GLASS_Z), seg=10)
    # relief valve with a red pull ring (off the top line, which leads the eye to the nozzle in first person)
    base = VALVE_AT + VALVE_D * (TANK_R - 0.25)
    m.lathe('valve', [(0, 0.75), (0.7, 0.75), (0.8, 0.55), (1.8, 0.5), (1.9, 0.7), (2.3, 0.7), (2.4, 0)], base, VALVE_D, 10)
    lat = unit(np.cross(VALVE_D, X))
    c = base + VALVE_D * 3.25
    ring = [c + 0.75 * (np.cos(a) * VALVE_D + np.sin(a) * lat) for a in np.linspace(np.pi, 3 * np.pi, 17)]
    m.tube('pullring', [base + VALVE_D * 2.3] + ring + [ring[1]], 0.17, 5)
    # brass feed elbow from the tank's front head into the collar
    feed = [(TANK_X[1] - 0.3, 0, 4.4), (1.6, 0, 4.6), (1.0, 0, 2.0), (0.05, 0, 1.0)]
    m.tube('feed', bezier(feed, 10), 0.42, 8)
    m.lathe('ferrule', [(-0.5, 0.62), (0.4, 0.62), (0.5, 0.45), (0.5, 0)], feed[0], X, 8)
    m.lathe('ferrule', [(-0.2, 0.62), (0.5, 0.62), (0.6, 0.45), (0.6, 0)], (0.1, 0, 1.6), -Z, 8)
    # rear plunger handle (third person) and a hanger hook
    m.lathe('plunger', [(0, 0.35), (2.2, 0.35), (2.2, 0)], (TANK_X[0] + 0.2, 0, TANK[2]), -X, 8)
    m.prism('thandle', [(-0.45, TANK[2] - 0.45), (0.45, TANK[2] - 0.45), (0.45, TANK[2] + 0.45), (-0.45, TANK[2] + 0.45)], 'x',
            TANK_X[0] - 2.9, TANK_X[0] - 1.7, 0.15)
    m.prism('thandle', [(TANK_X[0] - 2.9, TANK[2] - 0.4), (TANK_X[0] - 2.0, TANK[2] - 0.4), (TANK_X[0] - 2.0, TANK[2] + 0.4),
                        (TANK_X[0] - 2.9, TANK[2] + 0.4)], 'y', -2.0, 2.0, 0.2)
    # twin lance: main tube, a lower bypass tube, yokes, fore-grip
    m.lathe('lance', [(0.8, 0), (0.8, 0.62), (21.0, 0.62), (21.0, 0)], seg=10)
    m.lathe('lance2', [(1.6, 0), (1.6, 0.42), (16.0, 0.42), (16.0, 0)], (0, 0, -1.9), seg=8)
    for yx in (1.2, 15.4, 19.6):
        lo = -2.6 if yx < 18 else -1.1
        m.prism('yoke', [(-0.9, lo), (0.9, lo), (0.95, 0.5), (0.6, 1.0), (-0.6, 1.0), (-0.95, 0.5)], 'x', yx, yx + 1.0, 0.15)
    rib = [(5.0, 0.62), (5.0, 1.25), (5.3, 1.5)]
    for k in range(9):
        x0 = 5.6 + k * 0.75
        rib += [(x0, 1.38), (x0 + 0.2, 1.62), (x0 + 0.45, 1.62), (x0 + 0.62, 1.42)]
    rib += [(12.6, 1.5), (12.9, 1.25), (12.9, 0.62)]
    m.lathe('fore', rib, seg=12, sharp=70)
    # quick coupler, nozzle
    m.lathe('coupler', [(20.8, 0.62), (20.8, 1.05), (21.1, 1.2), (22.6, 1.2), (22.75, 1.0), (23.0, 0.9)], seg=12)
    m.prism('coupler', hexagon(1.05, 0), 'x', 23.0, 23.9, 0.12)
    m.lathe('nozzle', [(23.9, 0.85), (24.1, 1.35), (24.5, 1.75), (26.0, 1.8), (26.3, 1.55), (26.5, 1.35), (NOZZLE, 1.2),
                       (NOZZLE, 0.45), (NOZZLE - 0.6, 0.35), (NOZZLE - 0.6, 0)], seg=16, sharp=50)
    return m


def paint(p, n, part, names, seed):
    """Material names and lightness offsets."""
    x, y, z = p.T
    L = np.zeros(len(p))
    mat = np.full(len(p), 'steel', dtype=object)
    is_ = {nm: part == i for i, nm in enumerate(names)}
    blotch = fbm(p, 1.6, 3, seed + 5)
    fine = fbm(p, 0.6, 2, seed + 6)
    side, up, end = np.abs(n[:, 1]) > 0.6, n[:, 2] > 0.5, np.abs(n[:, 0]) > 0.7
    base = {'body': 'yellow', 'cap': 'dark', 'collar': 'dark', 'nut': 'brass', 'grip': 'rubber', 'lever': 'yellow',
            'lock': 'red', 'bridge': 'dark', 'swivel': 'brass', 'hose': 'hose', 'tank': 'copper', 'band': 'dark',
            'saddle': 'dark', 'lug': 'steel', 'stem': 'brass', 'gauge': 'brass', 'fitting': 'brass', 'glass': 'glass',
            'guardring': 'brass', 'valve': 'brass', 'pullring': 'red', 'feed': 'brass',
            'ferrule': 'brass', 'plunger': 'steel', 'thandle': 'rubber', 'lance': 'steel', 'lance2': 'steel',
            'yoke': 'brass', 'fore': 'rubber', 'coupler': 'brass', 'nozzle': 'dark'}
    for nm, s in is_.items():
        mat[s] = base[nm]
    r = np.hypot(y, z)
    turn = np.arctan2(y, z)

    # body: a seam round the housing, screws, a dark band and worn paint
    s = is_['body']
    L[s] += line(x[s] + 7.6, 0.07) + line(x[s] + 3.4, 0.07)
    L[s & side] += dots(every(x[s & side] + 0.9, 3.6), z[s & side] + 1.6, 0.17)
    stripe = s & (np.abs(x + 5.5) < 1.1) & ~(blotch + 0.5 * fine > 0.35)
    mat[stripe] = 'dark'
    L[stripe] += line(every(x[stripe] - y[stripe] * 0.6 + z[stripe] * 0.6, 0.9), 0.22, 0.0) * -0.5
    chip = s & (fbm(p, 0.7, 3, seed + 12) > 0.42)
    mat[chip] = 'dark'
    s = is_['cap'] & end
    L[s] += dots(y[s], z[s] + 0.35, 0.3)
    s = is_['collar'] & ~end
    L[s] += 0.05 * (np.abs(every(turn[s], np.pi / 10)) * 1.75 < 0.1) * (np.abs(x[s] + 1.55) < 0.55)

    # grip: diamond stipple, finger grooves at the front; lever: a few ribs
    s = is_['grip']
    L[s & side] += 0.04 * np.where(((x[s & side] + z[s & side]) % 0.8 < 0.25) | ((x[s & side] - z[s & side]) % 0.8 < 0.25), -1.0, 0.3)
    front = s & (n[:, 0] > 0.6)
    L[front] -= 0.07 * (np.abs(every(z[front] + 0.6, 1.9)) < 0.3)
    s = is_['lever'] & (n[:, 0] < -0.6)
    L[s] += 0.05 * np.where(every(z[s], 0.7) > 0, 1, -1)
    s = is_['swivel']
    L[s] += 0.04 * (np.abs(every(np.arctan2(y[s], x[s] + 13.3), np.pi / 6)) < 0.12)
    s = is_['hose']
    L[s] += 0.05 * np.where((x[s] * 1.4 + 1.1 * y[s] + z[s]) % 0.55 < 0.27, 1, -1)

    # tank: welded seams, rivet rows by the heads, a warning plate, patina
    t = is_['tank']
    tp = p - TANK
    tr, ta = np.hypot(tp[:, 1], tp[:, 2]), np.arctan2(tp[:, 1], tp[:, 2])
    L[t] += line(x[t] - TANK_X[0] - 1.8, 0.08) + line(x[t] - TANK_X[1] + 1.8, 0.08) + line(x[t] - TANK[0], 0.06)
    weld = t & (np.abs(ta - np.pi) < 0.06) & (tr > TANK_R - 0.2)
    L[weld] -= 0.08
    for rx in (-12.7, -1.3):
        sel = t & (tr > TANK_R - 0.2)
        L[sel] += dots(x[sel] - rx, every(ta[sel] + 0.15, np.pi / 7) * TANK_R, 0.16)
    plate = t & (np.abs(x - TANK[0]) < 2.6) & (np.abs(ta - PLATE_TA) < 0.55)
    mat[plate & ~(blotch > 0.38)] = 'yellow'
    pv = (ta - PLATE_TA) * TANK_R
    bars = plate & (np.abs(x - TANK[0]) < 2.0) & (np.abs(every(pv, 0.55)) < 0.12) & (np.abs(pv) < 0.9)
    bars &= (np.abs(every(x - TANK[0], 0.5)) < 0.17) | (np.abs(x - TANK[0]) < 1.2)
    mat[bars] = 'rubber'
    L[plate] += dots(np.abs(x[plate] - TANK[0]) - 2.3, np.abs(pv[plate]) - 1.25, 0.14)
    # verdigris gathers by the straps and fittings
    near = np.minimum(np.abs(x - BANDS[0]), np.abs(x - BANDS[1]))
    for q in ((-12.0, GLASS_Y, GLASS_Z), (-3.4, GLASS_Y, GLASS_Z), VALVE_AT + VALVE_D * TANK_R,
              (TANK_X[1], 0, 4.4)):
        near = np.minimum(near, np.linalg.norm(p - q, axis=1))
    # and runs down the sides from the valve and the sight glass's arms
    drip = np.zeros(len(p))
    for sx, sa in ((VALVE_AT[0], np.arctan2(VALVE_D[1], VALVE_D[2])), (-12.0, 0.95), (-3.4, 0.95), (-8.0, 0.95)):
        width = 0.35 + 0.25 * fbm(p * [0.3, 3, 3], 0.6, 2, seed + 16 + int(sx))
        streak = (np.abs(x - sx - 0.25 * np.sin(z * 2.1)) < width) & (ta < sa) & (ta > sa - 1.6)
        drip = np.maximum(drip, streak * smoothstep(sa - 1.6, sa - 0.2, ta))
    green = t & (fbm(p, 0.8, 3, seed + 14) + 0.5 * smoothstep(1.6, 0.4, near) + 0.6 * drip > 0.55)
    mat[green] = 'patina'
    # hammered: shallow dents; polished: a highlight along the upper left
    L[t] += 0.04 * cells(p[t] * [0.8, 1.3, 1.3], 0.9, seed + 15) + 0.09 * smoothstep(0.32, 0.05, np.abs(ta[t] - 0.35))
    L[t] -= 0.05 * smoothstep(1.2, 2.2, np.abs(ta[t]))
    s = is_['band'] & ~end
    bx = np.where(x < sum(BANDS) / 2, *BANDS)
    L[s] += dots(x[s] - bx[s], every(ta[s] - np.pi / 2, np.pi) * TANK_R, 0.2)
    s = is_['lug'] & side
    L[s] += dots(x[s] - np.where(x[s] < sum(BANDS) / 2, *BANDS), z[s] - TANK[2] - 2.9, 0.22)

    # gauge: cream face, ticks, a red zone and a needle, a glass rim
    g = is_['gauge']
    gp = p - GAUGE_AT
    gu = gp @ unit(np.cross(GAUGE_N, Y))
    gv = gp @ Y
    gr, ga = np.hypot(gu, gv), np.degrees(np.arctan2(gv, gu))
    face = g & (gp @ GAUGE_N > 1.3) & (gr < 1.6)
    mat[face] = 'face'
    tick = face & (gr > 1.08) & (gr < 1.42) & (np.abs(every(ga, 30)) < 6) & (np.abs(ga) < 125)
    red = face & (gr > 1.12) & (ga < -60) & (ga > -125)
    mat[red] = 'red'
    mat[tick] = 'rubber'
    na = np.radians(-35)
    along, off = gu * np.cos(na) + gv * np.sin(na), -gu * np.sin(na) + gv * np.cos(na)
    mat[face & (along > -0.25) & (along < 1.25) & (np.abs(off) < 0.1)] = 'red'
    mat[face & (gr < 0.2)] = 'dark'
    L[g & ~face] += 0.04 * (np.abs(every(ga[g & ~face], 20)) < 3)

    # sight glass: water to a wavy level, dark glass above, bubbles, a highlight
    s = is_['glass']
    lz = z - GLASS_Z
    level = 0.28 + 0.06 * np.sin(x * 1.7)
    wet = s & (lz < level)
    mat[wet] = 'water'
    L[wet] += 0.06 * (np.abs(lz[wet] - level[wet]) < 0.07) - 0.04 * (lz[wet] < -0.3)
    bub = wet & (np.hypot(every(x, 1.3), lz + 0.2 + 0.1 * np.sin(x * 3)) < 0.12)
    L[bub] += 0.12
    hi = s & (np.abs((y - GLASS_Y) * 0.6 - lz * 0.8 - 0.3) < 0.08)
    L[hi] += 0.14
    L[s & ~wet] -= 0.08
    s = is_['fitting']
    L[s] += 0.03 * fine[s]

    # valve: a knurled cap
    s = is_['valve']
    vp = p[s] - VALVE_AT
    L[s] += 0.05 * np.where(every(np.arctan2(vp @ np.cross(VALVE_D, X), vp[:, 0]), np.pi / 8) > 0, 1, -1) * (vp @ VALVE_D > TANK_R + 1.5)
    L[is_['pullring']] += 0.04

    # lance: scratched steel getting darker and wetter to the nozzle
    for nm in ('lance', 'lance2', 'plunger'):
        s = is_[nm]
        L[s] += 0.05 * (np.abs(n[s, 2]) > 0.5) * (n[s, 2] > 0) - 0.06 * smoothstep(12.0, 21.0, x[s])
    s = is_['lance'] & (x > 13.0) & (x < 20.8)
    L[s] -= 0.04 * (fbm(p[s] * [0.3, 1, 1], 0.6, 2, seed + 40) > 0.1)
    s = is_['yoke'] & end
    L[s] += dots(y[s], z[s] - 0.3, 0.22) + dots(y[s], z[s] + 1.9, 0.22) * (x[s] < 17)
    s = is_['fore']
    L[s] += 0.05 * (r[s] > 1.55) - 0.03 * fbm(p[s], 0.5, 2, seed + 41)

    # coupler: knurled sleeve; nozzle: red tip ring, dark orifice, wet
    s = is_['coupler'] & ~end & (x < 22.7)
    L[s] += 0.05 * np.where((every(turn[s] * 1.2 + x[s] * 2.2, 0.5) > 0) ^ (every(turn[s] * 1.2 - x[s] * 2.2, 0.5) > 0), 1, -1)
    s = is_['nozzle']
    tip = s & (x > 26.25) & (r > 0.55)
    mat[tip] = 'red'
    mat[s & (r < 0.5) & (x > NOZZLE - 0.7)] = 'rubber'
    flute = s & (x > 24.4) & (x < 26.1)
    L[flute] += 0.06 * np.where(np.abs(every(turn[flute], np.pi / 6)) * 1.8 < 0.22, -1, 0.4)
    L[s] -= 0.03

    metal = np.isin(mat.astype(str), ('steel', 'dark', 'brass', 'copper'))
    L[metal] += 0.06 * (scratches(p, 0.35, 0.10, seed + 8) > 0.5)[metal]
    paint_ = mat == 'yellow'
    L[paint_] += 0.05 * (scratches(p, 0.5, 0.10, seed + 18) > 0.5)[paint_] - 0.05 * (fine[paint_] > 0.45)
    rust = (fbm(p, 0.9, 3, seed + 9) > 0.5) & np.isin(mat.astype(str), ('steel', 'dark')) & ~is_['lance']
    mat[rust] = 'rust'
    return mat, L


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument('dir', type=Path, nargs='?', default=Path('assets/washer'))
    ap.add_argument('--seed', type=int, default=1)
    ap.add_argument('--palette', type=Path)
    ap.add_argument('--preview', type=Path, help='write the atlas as PNG (needs Pillow)')
    a = ap.parse_args()
    d = a.dir if a.dir.is_absolute() else ROOT / a.dir

    mesh = build_mesh()
    texels, pos, nrm, st, tris, tri_part = mesh.build()
    tri_id, xyz, bary = rasterise(pos, st, tris, SIZE, SIZE)
    covered = tri_id >= 0
    k, bc, p = tri_id[covered], bary[covered], xyz[covered]
    w = np.column_stack([1 - bc.sum(1), bc])[..., None]
    n = unit((nrm[tris[k]] * w).sum(1))
    mat, L = paint(p, n, tri_part[k], mesh.parts, a.seed)

    # worn outer edges, dark inner ones; occlusion
    tp = pos[tris]
    fn = unit(np.cross(tp[:, 1] - tp[:, 0], tp[:, 2] - tp[:, 0]))
    edges = sharp_edges(pos, tris, fn, 32)
    bevel, seam = np.zeros(len(p)), np.zeros(len(p))
    for t in np.unique(k):
        ea, eb, convex = edges[t]
        if len(ea):
            sel = np.flatnonzero(k == t)
            dist = seg_dist(p[sel], pos[ea], pos[eb])
            for m, dst in ((convex, bevel), (~convex, seam)):
                if m.any():
                    dst[sel] = dist[:, m].min(1) < 0.14
    bevel *= 0.35 + 0.65 * (fbm(p, 1.1, 2, a.seed + 29) > -0.15)
    # paint wears through to steel on the yellow's outer edges
    worn = (mat == 'yellow') & (bevel > 0.5) & (fbm(p, 0.5, 2, a.seed + 30) > -0.1)
    mat[worn] = 'steel'
    ao = occlusion(p, n, seed=a.seed)
    grime = smoothstep(0.15, 0.5, fbm(p * np.array([1.4, 1.4, 0.4]), 1.8, 3, a.seed + 19))
    ramp, base, mottle, wear = (np.array([MATERIALS[m][i] for m in mat]) for i in range(4))
    L += (base + 0.045 * n[:, 2] + wear * bevel * (1 - ao) - 0.07 * seam - 0.20 * ao - 0.025 * grime
          + mottle * fbm(p, 2.2, 3, a.seed + 11) + mottle * speckle(p, 0.22, 0.2, a.seed + 3))

    pal = a.palette.read_bytes() if a.palette else palette_from_pak(
        os.environ.get('QUAKE_BASEDIR', ROOT / 'vkQuake directory with maps'))
    ramps = np.frombuffer(pal, np.uint8)[:224 * 3].reshape(14, 16, 3)
    pick = np.abs(srgb_to_oklab(ramps.astype(float))[..., 0][ramp] - L[:, None]).argmin(1)
    out = np.zeros((SIZE, SIZE, 3), np.uint8)
    out[covered] = ramps[ramp, pick]
    out = fill_gaps(out, covered)

    d.mkdir(parents=True, exist_ok=True)
    nv, nt, bounds = write_mdl(d / 'model.mdl.zlib', pos, nrm, st, tris, SIZE, b'powerwasher')
    (d / 'texture.rgb.zlib').write_bytes(zlib.compress(out.tobytes(), 9))
    info = dict(build=f'python3 tools/build_washer.py --seed {a.seed}', triangles=nt, vertices=nv,
                texture_size=SIZE, texels_per_unit=round(float(texels), 2), bounds=bounds, nozzle=[NOZZLE, 0.0, 0.0])
    (d / 'import.json').write_text(json.dumps(info, indent=2) + '\n')
    print(json.dumps(info), f'{covered.mean():.0%} of the atlas')
    if a.preview:
        from PIL import Image
        Image.fromarray(out).save(a.preview)


if __name__ == '__main__':
    main()
