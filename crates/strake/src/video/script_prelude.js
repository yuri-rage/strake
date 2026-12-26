// What a script widget can use: field(), option() and a canvas. Run before the script, in
// the same engine; given `host`, the only way out of it, which the script itself never gets.
//
// Nothing here is relied on for safety: a script can change any built-in this uses, and so
// what comes out. Strake checks every number and string it is handed (script.rs).
(function (host) {
    "use strict";
    const { sin, cos, tan, abs, atan2, sqrt, hypot, ceil, min, max, PI } = Math;
    const finite = Number.isFinite;
    const stringify = JSON.stringify;
    let now = null; // set while drawing
    let out = [];

    const atTop = (what) => {
        if (now) throw new Error(what + "() goes at the top of the script, not in draw()");
    };
    const time = (t) => (t === undefined && now ? now.t : +t);

    globalThis.field = (expr) => {
        atTop("field");
        const i = host.open(String(expr));
        return Object.freeze({
            name: String(expr),
            at: (t) => host.at(i, time(t)),
            smooth: (t) => host.smooth(i, time(t)),
            text: (t) => host.text(i, time(t)),
            range: (from, to, points) => host.range(i, +from, +to, points === undefined ? 300 : +points),
            min: host.min(i),
            max: host.max(i),
            unit: host.unit(i),
        });
    };
    globalThis.option = (name, value) => {
        atTop("option");
        return host.option(String(name), value);
    };

    // The same at every run, so a frame is drawn the same in the pane and in an export.
    let seed = 1;
    Math.random = () => {
        seed = (seed * 16807) % 2147483647;
        return seed / 2147483647;
    };
    Date.now = () => (now && now.utc !== null ? now.utc : NaN);

    class Canvas {
        #m = [1, 0, 0, 1, 0, 0];
        #saved = [];
        #paths = [];
        #last = [0, 0];
        constructor(width, height) {
            Object.defineProperty(this, "width", { value: width, enumerable: true });
            Object.defineProperty(this, "height", { value: height, enumerable: true });
            this.fillStyle = "#ebebeb";
            this.strokeStyle = "#ebebeb";
            this.lineWidth = 1;
            this.globalAlpha = 1;
            this.font = 16;
            this.textAlign = "left";
            this.textBaseline = "alphabetic";
        }
        static #kept = ["fillStyle", "strokeStyle", "lineWidth", "globalAlpha", "font", "textAlign", "textBaseline"];

        save() {
            const s = { m: this.#m.slice() };
            for (const k of Canvas.#kept) s[k] = this[k];
            this.#saved.push(s);
        }
        restore() {
            const s = this.#saved.pop();
            if (!s) return;
            this.#m = s.m;
            for (const k of Canvas.#kept) this[k] = s[k];
        }
        #by(a, b, c, d, e, f) {
            const [A, B, C, D, E, F] = this.#m;
            this.#m = [A * a + C * b, B * a + D * b, A * c + C * d, B * c + D * d, A * e + C * f + E, B * e + D * f + F];
        }
        translate(x, y) { this.#by(1, 0, 0, 1, x, y); }
        rotate(r) { this.#by(cos(r), sin(r), -sin(r), cos(r), 0, 0); }
        scale(x, y) { this.#by(x, 0, 0, y === undefined ? x : y, 0, 0); }
        #at(x, y) {
            const [a, b, c, d, e, f] = this.#m;
            return [a * x + c * y + e, b * x + d * y + f];
        }
        #size() {
            const [a, b, c, d] = this.#m;
            return sqrt(abs(a * d - b * c));
        }

        beginPath() { this.#paths = []; }
        moveTo(x, y) {
            if (!finite(x) || !finite(y)) return;
            this.#paths.push({ p: [this.#at(x, y)], closed: false });
            this.#last = [x, y];
        }
        lineTo(x, y) {
            if (!finite(x) || !finite(y)) return;
            const path = this.#paths[this.#paths.length - 1];
            if (!path || path.closed) return this.moveTo(x, y);
            path.p.push(this.#at(x, y));
            this.#last = [x, y];
        }
        closePath() {
            const path = this.#paths[this.#paths.length - 1];
            if (path) path.closed = true;
        }
        rect(x, y, w, h) {
            this.moveTo(x, y);
            this.lineTo(x + w, y);
            this.lineTo(x + w, y + h);
            this.lineTo(x, y + h);
            this.closePath();
        }
        arc(x, y, r, from, to, ccw) { this.ellipse(x, y, r, r, 0, from, to, ccw); }
        ellipse(x, y, rx, ry, turn, from, to, ccw) {
            const all = 2 * PI;
            let sweep = to - from;
            if (!finite(sweep) || !finite(rx) || !finite(ry)) return;
            if (ccw) sweep = sweep <= -all ? -all : -(((-sweep % all) + all) % all);
            else sweep = sweep >= all ? all : ((sweep % all) + all) % all;
            // Straight pieces short enough not to show.
            const n = min(180, max(8, ceil((abs(sweep) * sqrt(max(abs(rx), abs(ry)) * this.#size() + 1)) * 1.6)));
            for (let i = 0; i <= n; i++) {
                const a = from + (sweep * i) / n;
                const [u, v] = [rx * cos(a), ry * sin(a)];
                this.lineTo(x + u * cos(turn) - v * sin(turn), y + u * sin(turn) + v * cos(turn));
            }
        }
        quadraticCurveTo(cx, cy, x, y) {
            const [sx, sy] = this.#last;
            for (let i = 1; i <= 24; i++) {
                const t = i / 24, s = 1 - t;
                this.lineTo(s * s * sx + 2 * s * t * cx + t * t * x, s * s * sy + 2 * s * t * cy + t * t * y);
            }
        }
        bezierCurveTo(ax, ay, bx, by, x, y) {
            const [sx, sy] = this.#last;
            for (let i = 1; i <= 32; i++) {
                const t = i / 32, s = 1 - t;
                const [k0, k1, k2, k3] = [s * s * s, 3 * s * s * t, 3 * s * t * t, t * t * t];
                this.lineTo(k0 * sx + k1 * ax + k2 * bx + k3 * x, k0 * sy + k1 * ay + k2 * by + k3 * y);
            }
        }
        fill() {
            for (const { p } of this.#paths)
                if (p.length > 2) out.push({ op: "fill", points: p, color: String(this.fillStyle), alpha: +this.globalAlpha });
        }
        stroke() {
            for (const { p, closed } of this.#paths)
                if (p.length > 1)
                    out.push({
                        op: "line", points: p, closed, width: this.lineWidth * this.#size(),
                        color: String(this.strokeStyle), alpha: +this.globalAlpha,
                    });
        }
        #apart(draw) {
            const [paths, last] = [this.#paths, this.#last];
            this.#paths = [];
            draw();
            this.#paths = paths;
            this.#last = last;
        }
        fillRect(x, y, w, h) { this.#apart(() => { this.rect(x, y, w, h); this.fill(); }); }
        strokeRect(x, y, w, h) { this.#apart(() => { this.rect(x, y, w, h); this.stroke(); }); }

        #px() {
            // A number, or as a canvas has it: "bold 20px sans-serif".
            if (typeof this.font === "number") return this.font;
            const px = String(this.font).split(" ").find((w) => w.endsWith("px"));
            return px ? parseFloat(px) : 16;
        }
        fillText(text, x, y) {
            if (!finite(x) || !finite(y)) return;
            const [px, py] = this.#at(x, y);
            const [a, b] = this.#m;
            out.push({
                op: "text", text: String(text), x: px, y: py, size: this.#px() * this.#size(), angle: atan2(b, a),
                align: String(this.textAlign), baseline: String(this.textBaseline),
                color: String(this.fillStyle), alpha: +this.globalAlpha,
            });
        }
        measureText(text) { return { width: [...String(text)].length * this.#px() * host.charWidth }; }
    }

    // Draw a frame with the script's draw(), and hand back what it drew.
    return (draw, width, height, frame) => {
        now = Object.freeze(frame);
        out = [];
        draw(new Canvas(width, height), now);
        return stringify(out);
    };
})
