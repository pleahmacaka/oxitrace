import type { SimplifiedPcbTrace } from "tscircuit"
import type { Design } from "./dsn"

type Node = string | Node[]

type WirePoint = Extract<SimplifiedPcbTrace["route"][number], { route_type: "wire" }>

type ViaPoint = Extract<SimplifiedPcbTrace["route"][number], { route_type: "via" }>

type RoutedTrace = SimplifiedPcbTrace & { source_trace_id?: string }

type Wire = { net: string, layer: string, width: number, points: number[][] }

export function parse(text: string): Node {
    const stack: Node[][] = [[]]
    let i = 0

    while (i < text.length) {
        const c = text[i]!

        if (c === "(") {
            stack.push([])
            i++
        } else if (c === ")") {
            const done = stack.pop()!

            stack.at(-1)!.push(done)
            i++
        } else if (c === "\"") {
            const end = text.indexOf("\"", i + 1)

            stack.at(-1)!.push(text.slice(i + 1, end))
            i = end + 1
        } else if (/\s/.test(c)) {
            i++
        } else {
            let end = i

            while (end < text.length && !/[\s()]/.test(text[end]!)) end++

            stack.at(-1)!.push(text.slice(i, end))
            i = end
        }
    }

    return stack[0]![0]!
}

const children = (n: Node, head: string) =>
    Array.isArray(n) ? n.filter((c): c is Node[] => Array.isArray(c) && c[0] === head) : []

const find = (n: Node, head: string): Node[] | undefined => {
    if (!Array.isArray(n)) return undefined
    if (n[0] === head) return n

    for (const c of n) {
        const hit = find(c, head)

        if (hit) return hit
    }

    return undefined
}

function scale(routes: Node) {
    const [, unit, value] = (find(routes, "resolution") ?? ["", "um", "1"]) as string[]
    const perMm = { mm: 1, um: 1000, mil: 1000 / 25.4, inch: 1 / 25.4 }[unit!] ?? 1000

    return 1 / (Number(value) * perMm)
}

function nearestConnection(design: Design, net: string, x: number, y: number) {
    const connections = design.groups.get(net)?.connections ?? []
    const distance = (c: (typeof connections)[number]) =>
        Math.min(...c.pointsToConnect.map(p => Math.hypot(p.x - x, p.y - y)))

    return connections.reduce((best, c) => (distance(c) < distance(best) ? c : best), connections[0]!)
}

export function toTraces(ses: string, design: Design): RoutedTrace[] {
    const tree = parse(ses)
    const routes = find(tree, "network_out")

    if (!routes) return []

    const k = scale(find(tree, "routes")!)
    const wires: Wire[] = []
    const vias: { net: string, x: number, y: number, key: string }[] = []
    const key = (x: number, y: number) => `${x.toFixed(4)},${y.toFixed(4)}`

    for (const net of children(routes, "net")) {
        const name = net[1] as string

        for (const w of children(net, "wire")) {
            const type = children(w, "type")[0]?.[1]

            if (type === "fix" || type === "protect") continue

            const [, layer, width, ...coords] = children(w, "path")[0] as string[]
            const points = []

            for (let i = 0; i + 1 < coords.length; i += 2) {
                points.push([Number(coords[i]) * k, Number(coords[i + 1]) * k])
            }

            wires.push({ net: name, layer: layer!, width: Number(width) * k, points })
        }

        for (const v of children(net, "via")) {
            const type = children(v, "type")[0]?.[1]

            if (type === "fix" || type === "protect") continue

            const x = Number(v[2]) * k
            const y = Number(v[3]) * k

            vias.push({ net: name, x, y, key: key(x, y) })
        }
    }

    const layersAt = new Map<string, Set<string>>()

    for (const w of wires) {
        for (const p of [w.points[0]!, w.points.at(-1)!]) {
            const at = key(p[0]!, p[1]!)

            layersAt.set(at, (layersAt.get(at) ?? new Set()).add(w.layer))
        }
    }

    const top = design.layers[0]!
    const bottom = design.layers.at(-1)!
    const used = new Set<string>()

    const viaPoint = (x: number, y: number, layer: string, start = false): ViaPoint => {
        const at = key(x, y)
        const other = [...(layersAt.get(at) ?? [])].find(l => l !== layer) ?? (layer === top ? bottom : top)

        used.add(at)

        return {
            route_type: "via",
            x,
            y,
            from_layer: start ? other : layer,
            to_layer: start ? layer : other,
            via_diameter: design.via.diameter,
            via_hole_diameter: design.via.hole,
        }
    }

    const viaKeys = new Set(vias.map(v => v.key))
    const counts = new Map<string, number>()

    const trace = (net: string, x: number, y: number, route: SimplifiedPcbTrace["route"]): RoutedTrace => {
        const connection = nearestConnection(design, net, x, y)
        const base = connection?.source_trace_id ?? connection?.name ?? net
        const n = counts.get(base) ?? 0

        counts.set(base, n + 1)

        return {
            type: "pcb_trace",
            pcb_trace_id: `${base}_${n}`,
            connection_name: connection?.name ?? net,
            source_trace_id: connection?.source_trace_id ?? connection?.rootConnectionName ?? connection?.name,
            route,
        }
    }

    const traces = wires.map(w => {
        const route: SimplifiedPcbTrace["route"] = w.points.map(
            ([x, y]): WirePoint => ({ route_type: "wire", x: x!, y: y!, width: w.width, layer: w.layer }),
        )
        const [sx, sy] = w.points[0]!
        const [ex, ey] = w.points.at(-1)!

        if (viaKeys.has(key(sx!, sy!)) && !used.has(key(sx!, sy!))) route.unshift(viaPoint(sx!, sy!, w.layer, true))
        if (viaKeys.has(key(ex!, ey!)) && !used.has(key(ex!, ey!))) route.push(viaPoint(ex!, ey!, w.layer))

        return trace(w.net, sx!, sy!, route)
    })

    for (const v of vias.filter(v => !used.has(v.key))) {
        traces.push(trace(v.net, v.x, v.y, [viaPoint(v.x, v.y, top)]))
    }

    return traces
}
