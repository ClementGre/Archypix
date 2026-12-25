// Lazy Leaflet, used by the factored `MapView` (point / bbox / circle pickers). Vanilla on purpose:
// the react-leaflet wrapper pulled a duplicate React copy and crashed with "Invalid hook call".

import type {DivIcon} from 'leaflet'

export type Leaflet = typeof import('leaflet')

/** Load Leaflet (CSS + JS) as its own bundled chunk. */
export async function loadLeaflet(): Promise<Leaflet> {
    const [L] = await Promise.all([import('leaflet'), import('leaflet/dist/leaflet.css')])
    return L
}

/** Leaflet parses strings as HTML: anything carrying text goes in as a node. */
export function textNode(text: string, className = ''): HTMLElement {
    const el = document.createElement('span')
    el.className = className
    el.textContent = text
    return el
}

/** The round pin / drag handle. */
export function dotIcon(L: Leaflet, color: string, size = 16): DivIcon {
    const html = textNode('', 'block h-3.5 w-3.5 rounded-full border-2 border-white shadow-[0_0_0_1px_rgba(0,0,0,.4)]')
    html.style.backgroundColor = color
    return L.divIcon({className: '', html, iconSize: [size, size], iconAnchor: [size / 2, size / 2]})
}

export function starIcon(L: Leaflet): DivIcon {
    const html = textNode('★', 'block text-lg leading-[14px] text-amber-500 [text-shadow:0_0_2px_rgba(0,0,0,.6),0_0_2px_rgba(0,0,0,.6)]')
    return L.divIcon({className: '', html, iconSize: [18, 18], iconAnchor: [9, 9]})
}

/** A selectable basemap: keyless, with attribution (CARTO's dropped: its basemaps now need a key). */
export interface Basemap {
    id: string
    label: string
    url: string
    attribution: string
    maxZoom: number
}

export const BASEMAPS: Basemap[] = [
    {
        id: 'osm',
        label: 'Streets',
        url: 'https://tile.openstreetmap.org/{z}/{x}/{y}.png',
        attribution: '© OpenStreetMap contributors',
        maxZoom: 19,
    },
    {
        id: 'satellite',
        label: 'Satellite',
        url: 'https://server.arcgisonline.com/ArcGIS/rest/services/World_Imagery/MapServer/tile/{z}/{y}/{x}',
        attribution: 'Imagery © Esri, Maxar, Earthstar Geographics',
        maxZoom: 19,
    },
]

export function basemapById(id: string): Basemap {
    return BASEMAPS.find((b) => b.id === id) ?? BASEMAPS[0]
}
