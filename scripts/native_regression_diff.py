"""Report ordered replay differences without discarding duplicates or malformed records."""

from collections import defaultdict, deque
import io
import json
import math
import re


JSON_SPACE = re.compile(rb"[ \t\r\n]*")
JSON_STRING = rb'"[^"\\\x00-\x1f]*+(?:\\(?:["\\/bfnrt]|u[0-9a-fA-F]{4})[^"\\\x00-\x1f]*+)*+"'
JSON_TOKEN = re.compile(JSON_SPACE.pattern + b"(" + JSON_STRING + rb"|[{}\[\]:,]|true|false|null|"
                        rb"-?(?:0|[1-9][0-9]*)(?:\.[0-9]+)?(?:[eE][+-]?[0-9]+)?)")


def mapping_value_end(raw, start, depth):
    # Read only token boundaries inside ignored values; never build their JSON trees.
    expected = []
    cursor = start
    while True:
        token = JSON_TOKEN.match(raw, cursor)
        if not token:
            raise ValueError(f"Invalid mapping value at byte {cursor}")
        kind = raw[token.start(1)]
        if kind in b"{[":
            expected.append(ord("}") if kind == ord("{") else ord("]"))
            if len(expected) + depth > 10_000:
                raise ValueError("Mapping diagnostic input exceeds 10000 nesting levels")
        elif kind in b"}]":
            if not expected or expected.pop() != kind:
                raise ValueError(f"Unbalanced mapping value at byte {cursor}")
        elif not expected and kind in b":,":
            raise ValueError(f"Missing mapping value at byte {cursor}")
        cursor = token.end()
        if not expected:
            return cursor


def mapping_members(raw, start, depth):
    if raw[start:start+1] != b"{":
        raise ValueError(f"Expected mapping object at byte {start}")
    cursor = JSON_SPACE.match(raw, start+1).end()
    if raw[cursor:cursor+1] == b"}":
        return
    while True:
        key = JSON_TOKEN.match(raw, cursor)
        if not key or raw[key.start(1)] != ord('"'):
            raise ValueError(f"Expected mapping member name at byte {cursor}")
        colon = JSON_SPACE.match(raw, key.end()).end()
        if raw[colon:colon+1] != b":":
            raise ValueError(f"Expected mapping member separator at byte {colon}")
        value = JSON_SPACE.match(raw, colon+1).end()
        cursor = JSON_SPACE.match(raw, mapping_value_end(raw, value, depth)).end()
        yield json.loads(raw[key.start(1):key.end()].decode("utf-8")), value
        separator = raw[cursor:cursor+1]
        if separator == b"}":
            return
        if separator != b",":
            raise ValueError(f"Expected mapping object separator at byte {cursor}")
        cursor += 1


def positive_id(value):
    if not re.fullmatch(r"\+?[0-9]+", value):
        return None
    digits = value.removeprefix("+").lstrip("0")
    if 0 < len(digits) <= 19:
        number = int(digits)
        if number <= (1 << 63) - 1:
            return number
    return None


def mapping_targets(compressed, needed):
    from compression.zstd import ZstdError, ZstdFile

    limit = 250 * 1024 * 1024
    try:
        with ZstdFile(io.BytesIO(compressed)) as stream:
            raw = stream.read(limit + 1)
    except ZstdError as error:
        raise ValueError(f"Cannot decompress mapping diagnostic input: {error}") from error
    if len(raw) > limit:
        raise ValueError("Mapping diagnostic input exceeds 250 MiB")
    targets = {}
    for name, offset in mapping_members(raw, JSON_SPACE.match(raw).end(), 1):
        namespace, _, identifier = name.partition(":")
        if namespace not in ("anilist", "mal"):
            continue
        key = (namespace, positive_id(identifier))
        if key not in needed:
            continue
        descriptors = {}
        if raw[offset:offset+1] == b"{":
            for descriptor, _ in mapping_members(raw, offset, 2):
                parts = descriptor.split(":", 2)
                if len(parts) == 3 and parts[0] == "tvdb_show" and (tvdb := positive_id(parts[1])):
                    descriptors[descriptor] = tvdb
        targets[key] = name, descriptors
    return targets


def decode_records(raw):
    def object_pairs(pairs):
        result = dict(pairs)
        if len(result) != len(pairs):
            raise ValueError("Duplicate JSON member in list response")
        return result

    def invalid_constant(value):
        raise ValueError(f"Invalid JSON constant in list response: {value}")

    def finite_float(value):
        number = float(value)
        if not math.isfinite(number):
            invalid_constant(value)
        return number

    return json.loads(raw.decode("utf-8"), object_pairs_hook=object_pairs,
                      parse_constant=invalid_constant, parse_float=finite_float)


def field(record, name, kind):
    value = record.get(name) if isinstance(record, dict) else None
    return value if type(value) is kind else None


class SourceRecords:
    def __init__(self, year, payloads):
        self.year, self.payloads = year, payloads
        self.by_title = defaultdict(list)
        self.by_tvdb = defaultdict(list)
        self.indexed = False
        self.error = None

    def index(self):
        self.indexed = True
        input_rows = {f"{year}.json": json.loads(self.payloads[f"{year}.json"])
                      for year in (self.year, self.year-1)}

        def source_keys(row):
            keys = [("anilist", row["id"])]
            if (mal := field(row, "idMal", int)) and mal > 0:
                keys.insert(0, ("mal", mal))
            return keys

        needed = {key for rows in input_rows.values() for row in rows for key in source_keys(row)}
        try:
            mapping = mapping_targets(self.payloads["mappings.json.zst"], needed)
        except (ImportError, OSError, ValueError, EOFError, RuntimeError) as error:
            self.error = str(error)
            mapping = {}
        for name, rows in input_rows.items():
            for position, row in enumerate(rows, 1):
                targets, ids = {}, set()
                for key in source_keys(row):
                    if key in mapping:
                        source, descriptors = mapping[key]
                        if descriptors:
                            targets[source] = list(descriptors)
                            ids.update(descriptors.values())
                candidate = {"input": name, "position": position, "record": row, "mapping_targets": targets}
                title = row.get("title")
                names = {f"Anime #{row['id']}"}
                names.update(value for key in ("english", "romaji") if (value := field(title, key, str)))
                for title in names:
                    self.by_title[title].append(candidate)
                for tvdb in ids:
                    self.by_tvdb[tvdb].append(candidate)

    def candidates(self, record, season):
        if not self.indexed:
            try:
                self.index()
            except (ValueError, TypeError, KeyError, RecursionError) as error:
                self.error = f"Cannot index replay source records: {error}"
        title = field(record, "title", str)
        tvdb = field(record, "tvdbId", int)
        matches = {}
        for rows in (self.by_title.get(title, ()), self.by_tvdb.get(tvdb, ())):
            for candidate in rows:
                if season == "WINTER" or candidate["input"] == f"{self.year}.json":
                    matches[candidate["input"], candidate["position"]] = candidate
        return list(matches.values())


def differences(before, after, sources, season):
    def identity(record):
        return json.dumps(record, sort_keys=True, separators=(",", ":"))

    left, right = list(map(identity, before)), list(map(identity, after))
    if left == right:
        return []

    pairs, used = {}, set()
    def pair(left_keys, right_keys):
        positions = defaultdict(deque)
        for index, key in enumerate(right_keys):
            if index not in used and key is not None:
                positions[key].append(index)
        for index, key in enumerate(left_keys):
            if index not in pairs and key is not None and positions[key]:
                other = positions[key].popleft()
                pairs[index] = other
                used.add(other)

    # Pair identical occurrences first, then matching IDs or titles for changed records.
    pair(left, right)
    for name, kind in (("tvdbId", int), ("title", str)):
        pair((field(row, name, kind) for row in before), (field(row, name, kind) for row in after))

    # An insertion or removal shifts positions, but only inversions change relative order.
    ordered = sorted(pairs.items())
    reordered = set()
    high = -1
    for index, other in ordered:
        if other < high:
            reordered.add(index)
        high = max(high, other)
    low = len(after)
    for index, other in reversed(ordered):
        if other > low:
            reordered.add(index)
        low = min(low, other)

    def occurrence(records, index):
        row = records[index]
        return {"position": index + 1, "record": row, "source_candidates": sources.candidates(row, season)}

    changes = []
    for index in range(len(before)):
        other = pairs.get(index)
        if other is None:
            changes.append({"kinds": ["missing"], "before": occurrence(before, index)})
            continue
        kinds = []
        if left[index] != right[other]:
            kinds.append("changed")
        if index in reordered:
            kinds.append("reordered")
        if kinds:
            changes.append({"kinds": kinds, "before": occurrence(before, index), "after": occurrence(after, other)})
    for index in range(len(after)):
        if index not in used:
            changes.append({"kinds": ["extra"], "after": occurrence(after, index)})
    return changes
