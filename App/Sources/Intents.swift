import AppIntents

/// Azioni per Comandi Rapidi, quindi anche per Tocco posteriore, AssistiveTouch, tasto Azione e Centro di Controllo.
struct BackIntent: AppIntent {
    static var title: LocalizedStringResource = "Indietro"
    static var description = IntentDescription("Torna indietro nell'app aperta, con lo swipe dal bordo sinistro.")
    static var openAppWhenRun = false

    @MainActor
    func perform() async throws -> some IntentResult {
        try await Controller.shared.back(.edgeSwipe)
        return .result()
    }
}

struct BackButtonIntent: AppIntent {
    static var title: LocalizedStringResource = "Tocca il pulsante Indietro"
    static var description = IntentDescription("Tocca in alto a sinistra, per le app che ignorano lo swipe.")
    static var openAppWhenRun = false

    @MainActor
    func perform() async throws -> some IntentResult {
        try await Controller.shared.back(.topButton)
        return .result()
    }
}

struct CloseSheetIntent: AppIntent {
    static var title: LocalizedStringResource = "Chiudi foglio"
    static var description = IntentDescription("Trascina verso il basso, per chiudere le schermate a foglio.")
    static var openAppWhenRun = false

    @MainActor
    func perform() async throws -> some IntentResult {
        try await Controller.shared.back(.pullDown)
        return .result()
    }
}

struct IndietroShortcuts: AppShortcutsProvider {
    static var appShortcuts: [AppShortcut] {
        AppShortcut(intent: BackIntent(), phrases: ["Vai indietro con \(.applicationName)"],
                    shortTitle: "Indietro", systemImageName: "chevron.backward")
    }
}
