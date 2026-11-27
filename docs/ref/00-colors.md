# Synapse reference — programmatic color sampling

Sampled with Pillow from the 5 full-resolution screenshots in `original/`
(colors quantized to 4-step buckets; percentages are share of pixels).

## Per-image sampling

### 18.32.39.png (3012x1460) — main dashboard-ish page
- Overall: **#202020 84.8%**, #000000 3.1%, #242424 2.2%, #282828 0.8%, #181818 0.7%, #141414 0.7%, #101010 0.6%
- Sidebar band: #202020 92.8%, #000000 3.2%
- Green accent avg (saturated greens): **#62B343**

### 18.32.51.png (2594x596) — wide strip page
- Overall: **#101010 52.2%**, **#202020 29.8%**, #1C1C1C 2.0%, #181818 1.8%
- Sidebar band: #101010 49.6%, #202020 36.5%
- Green avg: #529849

### 18.32.59.png (2870x978)
- Overall: **#202020 47.5%**, **#101010 41.6%**, #141414 1.2%, #181818 1.1%
- Green avg: **#68BF45**

### 18.33.02.png (764x420) — small dialog/panel
- Overall: **#202020 52.0%**, #101010 24.1%, **#000000 13.5%**, sidebar band shows text #CCCCCC
- Green avg: #54973B

### 18.33.21.png (2998x1634) — device customization page (large)
- Overall: **#202020 62.1%**, **#101010 21.6%**, #242424 1.7%
- Sidebar band: #202020 81.5%, #101010 11.9%, #242424 0.9%, #2C2C2C 0.7%
- Green avg: **#64B146**

## Derived canonical palette (screenshots + Razer CSS tokens)

| Role | Hex | Evidence |
|---|---|---|
| Main surface (page/cards) | **#202020** | 47–85% of every screenshot |
| Deep panels (sidebar bottom, strips, wells) | **#101010** | 12–52% of every screenshot |
| Elevated / hover surface | **#242424**–**#2C2C2C** | 0.7–2.2% (buttons/hover rows) |
| Void / black areas (render backplates) | **#000000** | up to 13.5% |
| Razer green accent | **#44D62C** (CSS token; screenshot averages #52–68B1xx are anti-aliased/glow-blended) | CSS 293 uses + green averages |
| Green hover / pressed | #55E73D / #3CBF27 | Razer CSS |
| Primary text | **#CCCCCC** (10th most common color in dialog shot; CSS `color:#ccc` x232) | screenshots + CSS |
| Secondary text | #999999 | CSS x59 |
| Dim text | #707070 | CSS |
| Emphasis text | #FFFFFF | CSS |
| Borders / dividers | **#5D5D5D** (also #4A4A4A, #515151) | CSS `1px solid #5d5d5d` x121 |
| Status orange | #FD8611 | CSS |
| Status red | #FD4949 / #C8323C | CSS |
| Radii | 3px controls · 5px cards · 14px pills | CSS x99/x46 |

Note: our current v0.3 theme uses #111 panels + #222 cards — the real app inverts
the emphasis: #202020 is the *main* surface and #101010 the *deep* one. Adjust.
