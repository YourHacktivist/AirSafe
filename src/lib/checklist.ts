import type { Key } from './i18n'

export interface CheckItem { id: string; key: Key; group: 'tests' | 'g1' | 'g2'; text?: Key }

export const CHECKLIST: CheckItem[] = [
  { id: 'reflect', key: 'ck.reflect', text: 'ck.reflectText', group: 'tests' },
  { id: 'ir', key: 'ck.ir', text: 'ck.irText', group: 'tests' },
  { id: 'smoke', key: 'ck.smoke', group: 'g1' },
  { id: 'clock', key: 'ck.clock', group: 'g1' },
  { id: 'usb', key: 'ck.usb', group: 'g1' },
  { id: 'lights', key: 'ck.lights', group: 'g1' },
  { id: 'toys', key: 'ck.toys', group: 'g1' },
  { id: 'tvbox', key: 'ck.tvbox', group: 'g2' },
  { id: 'wall', key: 'ck.wall', group: 'g2' },
  { id: 'shelves', key: 'ck.shelves', group: 'g2' },
]
