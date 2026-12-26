// The time, written as you like. In the format:
//   {HH} {MM} {SS} {mmm}    the log's time: hours, minutes, seconds, milliseconds
//   {h} {m} {s} {TotalS}    the same without leading zeros; all of it in seconds
//   {YYYY} {MO} {DD} {dHH} {dMM} {dSS}    the date and time in UTC
const format = option("Format", "{dHH}:{dMM}:{dSS}");
const color = option("Color", "#ebebeb");

function draw(ctx, now) {
    const two = (n) => String(n).padStart(2, "0");
    const t = Math.max(now.t, 0);
    const [h, m, s] = [Math.floor(t / 3600), Math.floor((t % 3600) / 60), Math.floor(t % 60)];
    const date = now.utc === null ? null : new Date(now.utc);
    const utc = (get) => (date ? two(get(date)) : "--");
    const parts = {
        HH: two(h), MM: two(m), SS: two(s), mmm: String(Math.floor((t % 1) * 1000)).padStart(3, "0"),
        h, m, s, TotalS: t.toFixed(3),
        YYYY: utc((d) => d.getUTCFullYear()), MO: utc((d) => d.getUTCMonth() + 1), DD: utc((d) => d.getUTCDate()),
        dHH: utc((d) => d.getUTCHours()), dMM: utc((d) => d.getUTCMinutes()), dSS: utc((d) => d.getUTCSeconds()),
    };
    let text = format;
    for (const k in parts) text = text.replaceAll("{" + k + "}", parts[k]);

    ctx.font = 100;
    ctx.font = Math.min(ctx.height * 0.8, (100 * ctx.width * 0.95) / ctx.measureText(text || " ").width);
    ctx.fillStyle = color;
    ctx.textAlign = "center";
    ctx.textBaseline = "middle";
    ctx.fillText(text, ctx.width / 2, ctx.height / 2);
}
