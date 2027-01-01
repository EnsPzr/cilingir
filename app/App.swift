import ServiceManagement
import SwiftUI

@main struct CilingirApp: App {
    @StateObject private var model = Model()
    var body: some Scene {
        MenuBarExtra { Panel().environmentObject(model) } label: { Image(systemName: model.icon).accessibilityLabel(appName) }
            .menuBarExtraStyle(.window)
    }
}

struct Panel: View {
    @ObservedObject private var t = L10n.shared
    @EnvironmentObject var model: Model
    @State private var erasing = false
    @State private var installing = false
    @State private var outdated = !Installer.current

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            HStack {
                Image(nsImage: NSImage(named: "AppIcon") ?? NSApp.applicationIconImage).resizable().frame(width: 22, height: 22).accessibilityHidden(true)
                Text(appName).font(.headline)
                Spacer()
                SettingsMenu(erase: { erasing = true }, install: install)
            }
            if model.status == nil || outdated { setup }
            else if erasing { EraseView { erasing = false } }
            else {
                if model.status!.needFDA { fda }
                if model.volumes.isEmpty { empty } else { ForEach(model.volumes) { VolumeRow(v: $0) } }
            }
            if let e = model.error {
                HStack(alignment: .top) {
                    Label(t.error(e), systemImage: "exclamationmark.triangle.fill").foregroundStyle(.red).fixedSize(horizontal: false, vertical: true)
                    Spacer()
                    Button(t("close"), systemImage: "xmark") { model.error = nil }.labelStyle(.iconOnly).buttonStyle(.borderless)
                }.font(.callout)
            }
            Text("🇹🇷 \(t("madeIn"))").font(.caption).foregroundStyle(.secondary).frame(maxWidth: .infinity)
        }
        .padding(14).frame(width: 330)
        .environment(\.layoutDirection, t.direction).environment(\.locale, t.locale)
        .onAppear { outdated = !Installer.current }
    }

    private func install() {
        installing = true; model.error = nil
        Task {
            if let e = await Installer.run("install") { model.error = e }
            try? await Task.sleep(for: .seconds(1))
            await model.refresh()
            outdated = !Installer.current
            installing = false
        }
    }
    private var setup: some View {
        VStack(alignment: .leading, spacing: 8) {
            Text(model.status == nil ? t("setupTitle") : t("updateTitle")).font(.title3.weight(.semibold))
            Text(t("setupBody"))
                .foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
            Button(installing ? t("installing") : model.status == nil ? t("install") : t("update"), action: install)
                .buttonStyle(.borderedProminent).disabled(installing)
        }
    }
    private var fda: some View {
        VStack(alignment: .leading, spacing: 8) {
            Label(t("fdaTitle"), systemImage: "lock.fill").font(.callout.weight(.semibold))
            Text(t("fdaBody", ["service": Installer.serviceName]))
                .font(.callout).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
            Button(t("openSettings")) { Installer.openFDA() }.buttonStyle(.borderedProminent)
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .padding(10).background(.orange.opacity(0.14), in: .rect(cornerRadius: 8))
    }
    private var empty: some View {
        HStack(spacing: 10) {
            Image(systemName: "externaldrive").font(.title2).foregroundStyle(.secondary)
            VStack(alignment: .leading) {
                Text(t("emptyTitle"))
                Text(model.status?.auto == true ? t("emptyAuto") : t("emptyManual")).font(.callout).foregroundStyle(.secondary)
            }
        }.padding(.vertical, 6)
    }
}

struct VolumeRow: View {
    @ObservedObject private var t = L10n.shared
    @EnvironmentObject var model: Model
    let v: Volume
    @State private var confirmForce = false
    private var waiting: Bool { v.state == "busy" || model.busy.contains(v.bsd) }

    private var line: (String, Color) {
        switch v.state {
        case "mounted" where !v.readonly: (t("stateWritable"), .green)
        case "mounted", "native": (t("stateReadOnly"), .orange)
        case "busy": (t("stateBusy"), .secondary)
        case "error": (t("stateError"), .red)
        default: (t("stateIdle"), .secondary)
        }
    }
    private var note: String? {
        switch v.reason {
        case "hibernated": t("noteHibernated")
        case "device": t("noteDevice")
        default: v.dirty && v.writable ? t("noteDirty") : nil
        }
    }
    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack(spacing: 10) {
                Image(systemName: "externaldrive.fill").font(.title2).foregroundStyle(line.1)
                VStack(alignment: .leading, spacing: 1) {
                    Text(v.name).fontWeight(.semibold).lineLimit(1)
                    Text(line.0).font(.callout).foregroundStyle(.secondary)
                }
                Spacer()
                if waiting { ProgressView().controlSize(.small) }
            }
            if let free = v.free, v.total > 0 {
                ProgressView(value: Double(v.total - free), total: Double(v.total)).tint(free * 10 < v.total ? .red : .accentColor)
                Text(t("space", ["free": t.size(free), "total": t.size(v.total)])).font(.caption).foregroundStyle(.secondary)
            }
            if !v.message.isEmpty { Text(t.error(v.message)).font(.callout).foregroundStyle(.red).fixedSize(horizontal: false, vertical: true) }
            if v.reason == "unclean" && v.mounted { problem }
            if let note { Text(note).font(.callout).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true) }
            if confirmForce { force } else { buttons }
        }
        .padding(10).background(.quaternary.opacity(0.5), in: .rect(cornerRadius: 8))
    }
    private var problem: some View {
        VStack(alignment: .leading, spacing: 4) {
            Label(t("problemTitle"), systemImage: "exclamationmark.triangle.fill").fontWeight(.semibold)
            Text(t("problemBody")).foregroundStyle(.secondary)
            Text(t("problemRepair"))
        }
        .font(.callout).fixedSize(horizontal: false, vertical: true)
        .frame(maxWidth: .infinity, alignment: .leading)
        .padding(8).background(.orange.opacity(0.18), in: .rect(cornerRadius: 6))
    }
    private var buttons: some View {
        ViewThatFits(in: .horizontal) {
            HStack { buttonList }.fixedSize()
            VStack(alignment: .leading) { buttonList }
        }.disabled(waiting)
    }
    @ViewBuilder private var buttonList: some View {
            if v.mounted {
                Button(t("open")) { if let m = v.mount { NSWorkspace.shared.open(URL(fileURLWithPath: m)) } }
                Button(t("eject")) { model.send("eject", v.bsd) }
            }
            if !v.writable && v.reason != "hibernated" && v.reason != "device" {
                if v.reason == "unclean" { Button(t("forceAsk")) { confirmForce = true } }
                else { Button(v.mounted ? t("mountWritable") : t("mount")) { model.send("mount", v.bsd) } }
            }
    }
    private var force: some View {
        VStack(alignment: .leading, spacing: 6) {
            Text(t("forceBody")).font(.callout).fixedSize(horizontal: false, vertical: true)
            HStack {
                Button(t("cancel")) { confirmForce = false }
                Button(t("forceDo"), role: .destructive) {
                    confirmForce = false
                    let b = v.bsd, m = model
                    m.send("unmount", b) { m.send("mount", b, ["force": true]) }
                }
            }
        }
    }
}

struct EraseView: View {
    @ObservedObject private var t = L10n.shared
    @EnvironmentObject var model: Model
    let done: () -> Void
    @State private var disk: Disk?
    @State private var label = "NTFS"
    @State private var sure = false
    private var running: Bool { disk.map { model.busy.contains($0.bsd) } ?? false }

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            Text(t("eraseTitle")).font(.title3.weight(.semibold))
            if (model.status?.disks ?? []).isEmpty {
                Text(t("noDisk")).foregroundStyle(.secondary)
                Button(t("back"), action: done)
            } else {
                Picker(t("disk"), selection: $disk) {
                    Text(t("choose")).tag(Disk?.none)
                    ForEach(model.status?.disks ?? []) { Text($0.title).tag(Disk?.some($0)) }
                }
                TextField(t("name"), text: $label)
                if let d = disk {
                    Toggle(t("sure", ["disk": d.title]), isOn: $sure).fixedSize(horizontal: false, vertical: true)
                }
                HStack {
                    Button(t("back"), action: done)
                    Spacer()
                    if running { ProgressView().controlSize(.small) }
                    Button(running ? t("erasing") : t("erase"), role: .destructive) { if let d = disk { model.send("erase", d.bsd, ["label": label], then: done) } }
                        .disabled(disk == nil || !sure || label.trimmingCharacters(in: .whitespaces).isEmpty)
                }.disabled(running)
            }
        }
        .disabled(running)
        .onChange(of: disk) { sure = false }
        // Seçili disk çekilirse aynı adı alan başka bir disk silinmesin.
        .onChange(of: model.status?.disks) { if let d = disk, !(model.status?.disks.contains(d) ?? false), !running { disk = nil } }
    }
}

struct SettingsMenu: View {
    @ObservedObject private var t = L10n.shared
    @EnvironmentObject var model: Model
    let erase, install: () -> Void
    @State private var login = SMAppService.mainApp.status == .enabled
    var body: some View {
        Menu {
            Toggle(t("auto"), isOn: .init(get: { model.status?.auto ?? true }, set: { model.send("auto", "", ["on": $0]) })).disabled(model.status == nil)
            Toggle(t("login"), isOn: .init(get: { login }, set: { on in
                do { if on { try SMAppService.mainApp.register() } else { try SMAppService.mainApp.unregister() } } catch { model.error = error.localizedDescription }
                login = SMAppService.mainApp.status == .enabled
            }))
            Picker(t("language"), selection: $t.choice) {
                Text(t("systemLanguage")).tag("")
                Divider()
                ForEach(t.languages, id: \.code) { Text(verbatim: $0.name).tag($0.code) }
            }
            Divider()
            Button(t("eraseMenu"), action: erase).disabled(model.status == nil)
            Divider()
            Button(t("reinstall"), action: install)
            Button(t("uninstall")) { Task { model.error = await Installer.run("uninstall"); await model.refresh() } }
            Divider()
            Button(t("quit")) { NSApp.terminate(nil) }
        } label: { Image(systemName: "gearshape") }
            .menuStyle(.borderlessButton).menuIndicator(.hidden).fixedSize().accessibilityLabel(t("settings"))
    }
}
