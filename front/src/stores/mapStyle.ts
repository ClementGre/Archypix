import {create} from 'zustand'
import {basemapById} from '@/lib/leaflet'

const LS_KEY = 'archypix_basemap'

function read(): string {
    try {
        return basemapById(localStorage.getItem(LS_KEY) ?? '').id
    } catch {
        return basemapById('').id
    }
}

interface MapStyleState {
    /** Selected basemap id (see `BASEMAPS` in `lib/leaflet.ts`). Shared by every map, persisted. */
    basemap: string
    setBasemap: (id: string) => void
}

export const useMapStyle = create<MapStyleState>((set) => ({
    basemap: read(),
    setBasemap: (id) => {
        try {
            localStorage.setItem(LS_KEY, id)
        } catch {
            // ignore quota / privacy-mode failures
        }
        set({basemap: id})
    },
}))
