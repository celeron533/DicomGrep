export function normalizeTagPattern(value) {
  const match = /^(?:\(([0-9a-fx]{4}),?([0-9a-fx]{4})\)|([0-9a-fx]{4}),?([0-9a-fx]{4}))$/i.exec(value.trim());
  return match ? `${match[1] ?? match[3]}${match[2] ?? match[4]}`.toLowerCase() : null;
}
