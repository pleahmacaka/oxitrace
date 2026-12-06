import type { Obstacle, SimpleRouteConnection, SimpleRouteJson } from "tscircuit"

export type Group = {
    net: string
    connections: SimpleRouteConnection[]
}

export type Design = {
    dsn: string
    groups: Map<string, Group>
    layers: string[]
    via: { name: string, diameter: number, hole: number }
}

const um = (mm: number) => Math.round(mm * 10000) / 10

const quote = (s: string) => `"${s.replaceAll("\"", "'")}"`

export function layerNames(count: number) {
    const inner = Array.from({ length: Math.max(count - 2, 0) }, (_, i) => `inner${i + 1}`)

    return count <= 1 ? ["top"] : ["top", ...inner, "bottom"]
}

function traceWidth(srj: SimpleRouteJson, c: SimpleRouteConnection) {
    return c.nominalTraceWidth ?? c.width ?? srj.nominalTraceWidth ?? srj.minTraceWidth
}

function connectionIds(c: SimpleRouteConnection) {
    return [
        c.name,
        c.rootConnectionName,
        c.netConnectionName,
        c.source_trace_id,
        ...(c.mergedConnectionNames ?? []),
        ...c.pointsToConnect.flatMap(p => [p.pcb_port_id, p.pointId]),
    ].filter((id): id is string => id !== undefined)
}

function contains(o: Obstacle, x: number, y: number, layer: string) {
    if (!o.layers.includes(layer)) return false

    const a = -((o.ccwRotationDegrees ?? 0) * Math.PI) / 180
    const dx = x - o.center.x
    const dy = y - o.center.y
    const lx = dx * Math.cos(a) - dy * Math.sin(a)
    const ly = dx * Math.sin(a) + dy * Math.cos(a)

    if (o.shape === "circle") return Math.hypot(lx, ly) <= o.width / 2 + 1e-6

    return Math.abs(lx) <= o.width / 2 + 1e-6 && Math.abs(ly) <= o.height / 2 + 1e-6
}

function corners(o: Obstacle, cx: number, cy: number) {
    const a = ((o.ccwRotationDegrees ?? 0) * Math.PI) / 180
    const w = o.width / 2
    const h = o.height / 2

    const box: [number, number][] = [[-w, -h], [w, -h], [w, h], [-w, h], [-w, -h]]

    return box.flatMap(([x, y]) => [
        um(cx + x * Math.cos(a) - y * Math.sin(a)),
        um(cy + x * Math.sin(a) + y * Math.cos(a)),
    ])
}

function shape(o: Obstacle, layer: string, cx: number, cy: number) {
    if (o.shape === "circle") return `(circle ${layer} ${um(o.width)} ${um(cx)} ${um(cy)})`

    if (!o.ccwRotationDegrees) {
        return `(rect ${layer} ${um(cx - o.width / 2)} ${um(cy - o.height / 2)} ${um(cx + o.width / 2)} ${um(cy + o.height / 2)})`
    }

    return `(polygon ${layer} 0 ${corners(o, cx, cy).join(" ")})`
}

function groupConnections(srj: SimpleRouteJson, pads: Obstacle[]) {
    const parent = srj.connections.map((_, i) => i)
    const find = (i: number): number => (parent[i] === i ? i : (parent[i] = find(parent[i]!)))
    const union = (a: number, b: number) => {
        parent[find(a)] = find(b)
    }

    const owner = new Map<string, number>()

    srj.connections.forEach((c, i) => {
        for (const id of [c.netConnectionName, c.rootConnectionName].filter(Boolean) as string[]) {
            const j = owner.get(`net:${id}`)

            if (j !== undefined) union(i, j)
            else owner.set(`net:${id}`, i)
        }

        for (const id of connectionIds(c)) {
            const j = owner.get(id)

            if (j !== undefined) union(i, j)
            else owner.set(id, i)
        }
    })

    const padOwners = pads.map(o => {
        const hits = [...new Set(o.connectedTo.map(id => owner.get(id)).filter(i => i !== undefined))]

        for (const j of hits.slice(1)) union(hits[0]!, j)

        return hits[0]
    })

    const groups = new Map<number, Group>()

    srj.connections.forEach((c, i) => {
        const root = find(i)
        const group = groups.get(root) ?? { net: `n${groups.size}`, connections: [] }

        group.connections.push(c)
        groups.set(root, group)
    })

    return {
        groups,
        padGroup: padOwners.map(i => (i === undefined ? undefined : groups.get(find(i)))),
        groupOf: (i: number) => groups.get(find(i))!,
    }
}

export function toDsn(srj: SimpleRouteJson): Design {
    const layers = layerNames(srj.layerCount)
    const onBoard = (l: string[]) => l.filter(n => layers.includes(n))
    const pads = srj.obstacles.filter(o => o.connectedTo.length > 0 && onBoard(o.layers).length > 0)
    const keepouts = srj.obstacles.filter(o => o.connectedTo.length === 0)
    const { groups, padGroup, groupOf } = groupConnections(srj, pads)

    const diameter = srj.minViaPadDiameter ?? srj.min_via_pad_diameter ?? srj.minViaDiameter ?? 0.6
    const hole = srj.minViaHoleDiameter ?? srj.min_via_hole_diameter ?? 0.3
    const via = { name: `Via[0-${layers.length - 1}]_${um(diameter)}:${um(hole)}_um`, diameter, hole }
    const clearance = srj.minTraceToPadEdgeClearance ?? srj.defaultObstacleMargin ?? 0.15

    const padstacks = new Map<string, string>()
    const pins: string[] = []
    const netPins = new Map<Group, string[]>()

    const addPin = (body: string, x: number, y: number, group?: Group) => {
        let name = padstacks.get(body)

        if (name === undefined) {
            name = `ps${padstacks.size}`
            padstacks.set(body, name)
        }

        const id = `p${pins.length}`

        pins.push(`(pin ${name} ${id} ${um(x)} ${um(y)})`)

        if (group) netPins.set(group, [...(netPins.get(group) ?? []), `board-${id}`])
    }

    pads.forEach((o, i) => {
        const body = onBoard(o.layers).map(l => `(shape ${shape(o, l, 0, 0)})`).join(" ")

        addPin(body, o.center.x, o.center.y, padGroup[i])
    })

    srj.connections.forEach((c, i) => {
        const group = groupOf(i)
        const width = traceWidth(srj, c)

        for (const p of c.pointsToConnect) {
            const covered = pads.some((o, j) => padGroup[j] === group && contains(o, p.x, p.y, p.layer))

            if (!covered && layers.includes(p.layer)) {
                addPin(`(shape (circle ${p.layer} ${um(width)}))`, p.x, p.y, group)
            }
        }
    })

    const boundary = srj.outline?.length
        ? `(path pcb 0 ${[...srj.outline, srj.outline[0]!].flatMap(p => [um(p.x), um(p.y)]).join(" ")})`
        : `(rect pcb ${um(srj.bounds.minX)} ${um(srj.bounds.minY)} ${um(srj.bounds.maxX)} ${um(srj.bounds.maxY)})`

    const keepoutLines = keepouts.flatMap(o =>
        onBoard(o.layers).map(l => `(keepout "" ${shape(o, l, o.center.x, o.center.y)})`),
    )

    const widths = new Map<number, string[]>()

    for (const g of groups.values()) {
        const w = Math.max(...g.connections.map(c => traceWidth(srj, c)))

        widths.set(w, [...(widths.get(w) ?? []), g.net])
    }

    const classes = [...widths].map(
        ([w, nets], i) =>
            `(class c${i} ${nets.join(" ")} (circuit (use_via ${quote(via.name)})) (rule (width ${um(w)}) (clearance ${um(clearance)})))`,
    )

    const netByName = new Map(srj.connections.map((c, i) => [c.name, groupOf(i)]))
    const fixed = (srj.traces ?? []).flatMap(t => {
        const net = netByName.get(t.connection_name ?? "")?.net
        const tag = `${net ? `(net ${net}) ` : ""}(type fix)`

        return t.route.flatMap((p, i) => {
            const q = t.route[i + 1]

            if (p.route_type === "via") {
                return [`(via ${quote(via.name)} ${um(p.x)} ${um(p.y)} ${tag})`]
            }

            if (p.route_type !== "wire" || q?.route_type !== "wire" || q.layer !== p.layer) return []

            return [`(wire (path ${p.layer} ${um(p.width)} ${um(p.x)} ${um(p.y)} ${um(q.x)} ${um(q.y)}) ${tag})`]
        })
    })

    const viaShapes = layers.map(l => `(shape (circle ${l} ${um(diameter)}))`).join(" ")

    const dsn = [
        "(pcb tscircuit",
        "(parser (string_quote \") (space_in_quoted_tokens on))",
        "(resolution um 10)",
        "(unit um)",
        "(structure",
        ...layers.map((l, i) => `(layer ${l} (type signal) (property (index ${i})))`),
        `(boundary ${boundary})`,
        `(via ${quote(via.name)})`,
        `(rule (width ${um(srj.minTraceWidth)}) (clearance ${um(clearance)}))`,
        ...keepoutLines,
        ")",
        "(placement (component board (place board 0 0 front 0)))",
        "(library",
        `(image board ${pins.join(" ")})`,
        ...[...padstacks].map(([body, name]) => `(padstack ${name} ${body} (attach off))`),
        `(padstack ${quote(via.name)} ${viaShapes} (attach off))`,
        ")",
        "(network",
        ...[...groups.values()].map(g => `(net ${g.net} (pins ${(netPins.get(g) ?? []).join(" ")}))`),
        ...classes,
        ")",
        `(wiring ${fixed.join(" ")})`,
        ")",
    ].join("\n")

    return { dsn, groups: new Map([...groups.values()].map(g => [g.net, g])), layers, via }
}
