"""Draw the stacked photo and download badge, then size it for Edge."""

import argparse
from pathlib import Path

from PIL import Image, ImageDraw


DESIGN_SIZE = 128
SUPERSAMPLE = 4
DAY = {
    "back": "#DED4F7", "back_edge": "#AA96DF", "back_inset": "#EDE7FB",
    "shadow": "#BEACEC", "frame": "#FCFAFF", "frame_edge": "#9E8BD9",
    "sky": "#E1E9FE", "sun": "#FFDEA7", "ridge": "#9AAEE7", "hills": "#B7A4EC",
    "badge_rim": "#FDFBFF", "badge_edge": "#AD99E3", "badge": "#7962CD",
}
NIGHT = {
    "back": "#55517F", "back_edge": "#AA95E4", "back_inset": "#69608D",
    "shadow": "#625485", "frame": "#C6BAEE", "frame_edge": "#8C79CE",
    "sky": "#2B3759", "sun": "#FFE4B1", "ridge": "#647BAE", "hills": "#7966AE",
    "badge_rim": "#DFD5F9", "badge_edge": "#A38CDD", "badge": "#7354BF",
}


def point(*coords):
    return tuple(round(coord * SUPERSAMPLE) for coord in coords)


def layer(mode="RGBA"):
    side = DESIGN_SIZE * SUPERSAMPLE
    return Image.new(mode, (side, side))


def rounded(draw, bounds, radius, color, outline=None, width=1):
    draw.rounded_rectangle(
        point(*bounds), round(radius * SUPERSAMPLE), fill=color,
        outline=outline, width=round(width * SUPERSAMPLE),
    )


def curve(start, control_a, control_b, end):
    for step in range(17):
        t = step / 16
        u = 1 - t
        yield tuple(
            u**3 * a + 3 * u**2 * t * b + 3 * u * t**2 * c + t**3 * d
            for a, b, c, d in zip(start, control_a, control_b, end)
        )


def draw_landscape(colors, night):
    picture = layer()
    draw = ImageDraw.Draw(picture)
    draw.rectangle(point(16, 33, 105, 93), fill=colors["sky"])
    draw.ellipse(point(26, 42, 47, 63), fill=colors["sun"])
    if night:
        draw.ellipse(point(33, 38, 51, 57), fill=colors["sky"])
        for x, y, radius in ((59, 44, 2.6), (80, 48, 1.7), (90, 41, 1.2)):
            star = [(x, y - radius), (x + radius, y), (x, y + radius), (x - radius, y)]
            draw.polygon([point(*p) for p in star], fill="#DAD0FC")

    ridge = [*curve((12, 81), (25, 79), (40, 51), (54, 57)),
             *curve((54, 57), (66, 60), (77, 76), (107, 79))]
    draw.polygon([point(*p) for p in [*ridge, (107, 94), (12, 94)]], fill=colors["ridge"])
    hills = [*curve((12, 92), (39, 94), (64, 70), (78, 66)),
             *curve((78, 66), (90, 62), (98, 67), (107, 73))]
    draw.polygon([point(*p) for p in [*hills, (107, 94), (12, 94)]], fill=colors["hills"])

    clip = layer("L")
    rounded(ImageDraw.Draw(clip), (16, 33, 103, 92), 10, 255)
    picture.putalpha(clip)
    return picture


def rounded_line(draw, points, color, width):
    coords = [point(*p) for p in points]
    draw.line(coords, fill=color, width=round(width * SUPERSAMPLE), joint="curve")
    radius = width * SUPERSAMPLE / 2
    for x, y in coords:
        draw.ellipse((x - radius, y - radius, x + radius, y + radius), fill=color)


def draw_icon(colors, night=False):
    artwork = layer()
    backing = layer()
    draw = ImageDraw.Draw(backing)
    rounded(draw, (23, 15, 112, 90), 16, colors["back"], colors["back_edge"], 2.2)
    rounded(draw, (29, 21, 106, 83), 12, colors["back_inset"])
    artwork.alpha_composite(backing.rotate(-12, Image.Resampling.BICUBIC, center=point(67, 51)))

    draw = ImageDraw.Draw(artwork)
    rounded(draw, (11, 29, 113, 106), 17, colors["shadow"])
    rounded(draw, (9, 26, 110, 103), 17, colors["frame"], colors["frame_edge"], 2.3)
    artwork.alpha_composite(draw_landscape(colors, night))

    draw = ImageDraw.Draw(artwork)
    draw.ellipse(point(74, 73, 123, 122), fill=colors["badge_rim"],
                 outline=colors["badge_edge"], width=round(1.5 * SUPERSAMPLE))
    draw.ellipse(point(78, 77, 119, 118), fill=colors["badge"])
    white = "#FFFDFE"
    rounded_line(draw, [(98.5, 85), (98.5, 99.5)], white, 3.2)
    rounded_line(draw, [(92, 94), (98.5, 100.5), (105, 94)], white, 3.2)
    rounded_line(draw, [(89, 101), (89, 107), (108, 107), (108, 101)], white, 2.8)
    return artwork


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("output", type=Path)
    args = parser.parse_args()
    args.output.mkdir(parents=True, exist_ok=True)
    for colors, night, suffix in [(DAY, False, ""), (NIGHT, True, "night-")]:
        icon = draw_icon(colors, night)
        for size in (16, 32, 48, 128):
            painting = icon.resize((size, size), Image.Resampling.LANCZOS)
            painting.save(args.output / f"icon-{suffix}{size}.png", optimize=True)
