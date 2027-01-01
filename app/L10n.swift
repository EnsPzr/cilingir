import Foundation
import SwiftUI

/// Metinler locales/<kod>.json dosyalarından gelir; eksik dil ya da anahtar İngilizceye düşer.
@MainActor final class L10n: ObservableObject {
    static let shared = L10n()
    /// Boş dize: sistem dilini izle.
    @Published var choice: String { didSet { UserDefaults.standard.set(choice, forKey: "language"); load() } }
    @Published private(set) var code = "en"
    let languages: [(code: String, name: String)]
    private let all: [String: [String: String]]
    private var strings: [String: String] = [:]

    private init() {
        var m: [String: [String: String]] = [:]
        for u in Bundle.main.urls(forResourcesWithExtension: "json", subdirectory: "locales") ?? [] {
            m[u.deletingPathExtension().lastPathComponent] = (try? Data(contentsOf: u)).flatMap { try? JSONDecoder().decode([String: String].self, from: $0) }
        }
        all = m
        languages = m.map { ($0.key, $0.value["_name"] ?? $0.key) }.sorted { $0.1.localizedStandardCompare($1.1) == .orderedAscending }
        choice = UserDefaults.standard.string(forKey: "language") ?? ""
        load()
    }
    private func load() {
        code = all[choice] != nil ? choice : Self.match(Array(all.keys), Locale.preferredLanguages)
        strings = all[code] ?? [:]
    }
    /// Tercih sırasındaki ilk desteklenen dil. Hiçbiri yoksa İngilizce.
    nonisolated static func match(_ have: [String], _ want: [String]) -> String {
        for w in want {
            if have.contains(w) { return w }
            let l = Locale.Language(identifier: w), base = l.languageCode?.identifier ?? w
            let script = Locale.Language(identifier: l.maximalIdentifier).script?.identifier ?? ""
            let tries = switch base {
            case "pt": [l.region == nil || l.region == "BR" ? "pt-BR" : "pt-PT"]
            case "zh", "yue": ["zh-" + (script == "Hant" ? "Hant" : "Hans")]
            case "no", "nn": ["nb"]
            case "tl": ["fil"]
            default: [base]
            }
            if let t = tries.first(where: have.contains) { return t }
        }
        return "en"
    }
    var locale: Locale { Locale(identifier: code) }
    var direction: LayoutDirection { locale.language.characterDirection == .rightToLeft ? .rightToLeft : .leftToRight }

    func callAsFunction(_ key: String, _ args: [String: String] = [:]) -> String {
        args.reduce(strings[key] ?? all["en"]?[key] ?? key) { $0.replacingOccurrences(of: "{\($1.key)}", with: $1.value) }
    }
    /// Servis ya bir metin anahtarı ya da sistemden gelen ham ayrıntı gönderir.
    func error(_ e: String) -> String { all["en"]?[e] != nil ? self(e) : self("errOther", ["detail": e]) }
    func size(_ n: Int64) -> String { n.formatted(.byteCount(style: .file).locale(locale)) }
}
