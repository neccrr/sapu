import SapuFFI
import SwiftUI

/// The open folder as tiles, sized by what each item takes on disk, like the
/// treemap in Sapu.app. Folders show one level of their contents.
/// Click to select, double-click to open a folder, right-click for actions.
struct TreemapView: View {
    @EnvironmentObject var model: AppModel
    let folder: FileEntry?
    /// The same items as the list beside it.
    let rows: [FileEntry]
    @Binding var selection: String?
    @Binding var pending: Pending?
    let open: (FileEntry) -> Void

    @State private var tiles: [MapTile] = []
    /// The tile under the pointer.
    @State private var hovered: Int?

    /// What the layout depends on. A change means a new layout.
    private struct Source: Equatable {
        let generation: Int
        let folder: String?
        let size: CGSize
    }

    var body: some View {
        GeometryReader { geo in
            let source = Source(generation: model.generation, folder: folder?.path, size: geo.size)
            TileCanvas(tiles: tiles, hovered: hovered, selected: selection)
                .contentShape(Rectangle())
                .onContinuousHover { phase in
                    switch phase {
                    case let .active(point):
                        let index = tiles.firstIndex { $0.rect.contains(point) }
                        if index != hovered { hovered = index }
                    case .ended:
                        hovered = nil
                    }
                }
                .gesture(SpatialTapGesture(count: 2).onEnded { tap in
                    if let entry = item(at: tap.location), entry.hasChildren { open(entry) }
                })
                .simultaneousGesture(SpatialTapGesture().onEnded { tap in
                    if let entry = item(at: tap.location) { selection = entry.path }
                })
                .contextMenu {
                    if let entry = hovered.flatMap(item(for:)) {
                        if entry.hasChildren {
                            Button("Open") { open(entry) }
                        }
                        EntryMenu(entry: entry, pending: $pending)
                    }
                }
                .overlay(alignment: cardAlignment(in: geo.size)) { hoverCard }
                .onAppear { reload(geo.size) }
                .onChange(of: source) { new in reload(new.size) }
        }
        // The list beside it has the same items, readable by VoiceOver.
        .accessibilityHidden(true)
    }

    private func reload(_ size: CGSize) {
        hovered = nil
        tiles = model.treemap(of: folder, size: size)
    }

    private func item(for index: Int) -> FileEntry? {
        guard tiles.indices.contains(index), let path = tiles[index].path else { return nil }
        return rows.first { $0.path == path }
    }

    private func item(at point: CGPoint) -> FileEntry? {
        tiles.firstIndex { $0.rect.contains(point) }.flatMap(item(for:))
    }

    /// The card sits at the end of the map away from the pointer's tile.
    private func cardAlignment(in size: CGSize) -> Alignment {
        guard let hovered, tiles.indices.contains(hovered) else { return .bottom }
        return tiles[hovered].rect.midY > size.height / 2 ? .top : .bottom
    }

    @ViewBuilder
    private var hoverCard: some View {
        if let hovered, tiles.indices.contains(hovered) {
            let tile = tiles[hovered]
            let entry = item(for: hovered)
            let total = max(1, tiles.reduce(0) { $0 + $1.size })
            VStack(alignment: .leading, spacing: 2) {
                Text(tile.name).font(.callout.weight(.medium)).lineLimit(1).truncationMode(.middle)
                Text("\(Format.size(tile.size)), \(String(format: "%.1f", Double(tile.size) / Double(total) * 100))% of this folder")
                    .monospacedDigit()
                if let entry, entry.isDir {
                    Text("\(Format.count(entry.files)) files\(entry.hasChildren ? ", double-click to open" : "")")
                }
                if let opinion = entry?.opinion {
                    Text("\(opinion.verdict.short)\(opinion.fromAi ? " (AI)" : ""): \(opinion.reason)")
                        .lineLimit(3)
                }
            }
            .font(.caption)
            .foregroundStyle(.primary)
            .padding(.horizontal, 12)
            .padding(.vertical, 8)
            .glassPanel(cornerRadius: 12)
            .padding(10)
            .allowsHitTesting(false)
        }
    }
}

/// Draws the tiles. Kept apart so it only redraws when something it shows changes.
private struct TileCanvas: View {
    let tiles: [MapTile]
    let hovered: Int?
    let selected: String?
    @Environment(\.colorScheme) private var scheme

    var body: some View {
        Canvas { context, _ in
            for (index, tile) in tiles.enumerated() {
                draw(tile, index, in: context)
            }
        }
    }

    private func draw(_ tile: MapTile, _ index: Int, in context: GraphicsContext) {
        let rect = tile.rect.insetBy(dx: 1.5, dy: 1.5)
        guard !rect.isNull, rect.width >= 1, rect.height >= 1 else { return }
        let shape = Path(roundedRect: rect, cornerRadius: 8, style: .continuous)

        guard let path = tile.path else {
            context.fill(shape, with: .color(TileColor.other(scheme)))
            return
        }
        let base = tile.isDir ? TileColor.folders[index % TileColor.folders.count] : TileColor.file(scheme)

        if tile.cells.isEmpty {
            context.fill(shape, with: .color(base))
            label(tile.name, tile.size, rect, big: true, in: context)
        } else {
            context.fill(shape, with: .color(base.opacity(0.55)))
            for (n, cell) in tile.cells.enumerated() {
                let r = cell.rect.insetBy(dx: 0.5, dy: 0.5)
                guard !r.isNull, r.width > 0, r.height > 0 else { continue }
                let color = cell.name == nil ? TileColor.other(scheme) : base.opacity(n % 2 == 0 ? 1 : 0.85)
                context.fill(Path(roundedRect: r, cornerRadius: 2), with: .color(color))
                if let name = cell.name { label(name, cell.size, r, big: false, in: context) }
            }
            var header = context
            header.clip(to: Path(CGRect(x: rect.minX + 5, y: rect.minY, width: rect.width - 10, height: 18)))
            header.draw(
                Text("\(tile.name)  \(Format.size(tile.size))").font(.system(size: 11)).foregroundColor(.primary),
                at: CGPoint(x: rect.minX + 6, y: rect.minY + 9),
                anchor: .leading
            )
        }

        if path == selected {
            let edge = Path(roundedRect: rect.insetBy(dx: 1, dy: 1), cornerRadius: 7, style: .continuous)
            context.stroke(edge, with: .color(.primary), lineWidth: 2.5)
        } else if index == hovered {
            context.stroke(shape, with: .color(.primary.opacity(0.55)), lineWidth: 1.5)
        }
    }

    /// Name and size in the top left corner, cut off at the tile's edge.
    private func label(_ name: String, _ size: UInt64, _ rect: CGRect, big: Bool, in context: GraphicsContext) {
        guard rect.width > (big ? 56 : 64), rect.height > 18 else { return }
        var text = context
        text.clip(to: Path(rect.insetBy(dx: 3, dy: 2)))
        text.draw(
            Text(name).font(.system(size: big ? 13 : 11)).foregroundColor(TileColor.ink),
            at: CGPoint(x: rect.minX + 5, y: rect.minY + 3),
            anchor: .topLeading
        )
        guard rect.height > 36 else { return }
        text.draw(
            Text(Format.size(size)).font(.system(size: 11)).foregroundColor(TileColor.ink.opacity(0.8)),
            at: CGPoint(x: rect.minX + 5, y: rect.minY + (big ? 20 : 17)),
            anchor: .topLeading
        )
    }
}

/// The same tile colors as Sapu.app.
private enum TileColor {
    static let folders: [Color] = [
        rgb(217, 119, 87), // clay
        rgb(120, 150, 190), // slate blue
        rgb(143, 175, 128), // sage
        rgb(214, 172, 96), // ochre
        rgb(176, 132, 166), // mauve
        rgb(98, 163, 158), // teal
        rgb(201, 168, 132), // sand
        rgb(186, 106, 86), // rust
    ]
    static let ink = rgb(31, 30, 29)

    static func file(_ scheme: ColorScheme) -> Color {
        scheme == .dark ? rgb(120, 118, 112) : rgb(170, 168, 160)
    }

    static func other(_ scheme: ColorScheme) -> Color {
        scheme == .dark ? rgb(78, 77, 73) : rgb(205, 203, 195)
    }

    private static func rgb(_ r: Double, _ g: Double, _ b: Double) -> Color {
        Color(red: r / 255, green: g / 255, blue: b / 255)
    }
}

private extension MapTile {
    var rect: CGRect { CGRect(x: CGFloat(x), y: CGFloat(y), width: CGFloat(w), height: CGFloat(h)) }
}

private extension MapCell {
    var rect: CGRect { CGRect(x: CGFloat(x), y: CGFloat(y), width: CGFloat(w), height: CGFloat(h)) }
}
