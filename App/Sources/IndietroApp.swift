import SwiftUI
import UniformTypeIdentifiers

@main
struct IndietroApp: App {
    init() {
        Keys.register()
        Engine.installLog()
    }

    var body: some Scene {
        WindowGroup { MainView() }
    }
}

struct MainView: View {
    @ObservedObject private var controller = Controller.shared
    @ObservedObject private var log = Log.shared
    @Environment(\.scenePhase) private var scenePhase
    @AppStorage(Keys.host) private var host = "10.7.0.1"
    @AppStorage(Keys.height) private var height = 0.5
    @AppStorage(Keys.idle) private var idle = 60
    @AppStorage(Keys.keepAlive) private var keepAlive = true
    @State private var importing = false
    @State private var importError: String?

    private var isWorking: Bool {
        if case .working = controller.phase { return true }
        return false
    }

    private var isReady: Bool {
        if case .ready = controller.phase { return true }
        return false
    }

    var body: some View {
        NavigationStack {
            Form {
                pairing
                setup
                if isReady { test }
                triggers
                settings
                logSection
            }
            .navigationTitle("Indietro")
            .fileImporter(isPresented: $importing, allowedContentTypes: [.item]) { result in
                do {
                    try controller.importPairingFile(from: result.get())
                    importError = nil
                } catch {
                    importError = error.localizedDescription
                }
            }
            .onChange(of: scenePhase) { _, phase in
                if phase == .active { controller.refresh() }
            }
            .onChange(of: keepAlive) { controller.updateKeepAlive() }
        }
    }

    private var pairing: some View {
        Section {
            switch controller.pairing {
            case .waiting:
                HStack(spacing: 12) { ProgressView(); Text("In attesa di Impostazioni…").bold() }
                Text("1. Lascia aperta questa app e passa a **Impostazioni**.")
                Text("2. Vai in **Privacy e sicurezza → Modalità sviluppatore**.")
                Text("3. In fondo tocca la voce con il nome **\(Controller.pairingName)** e conferma.")
                Text("4. Torna qui.")
                Button("Annulla", role: .destructive) { controller.cancelPairing() }
            default:
                if controller.hasPairingFile {
                    Label("File di pairing presente", systemImage: "checkmark.circle.fill").foregroundStyle(.green)
                }
                if case .failed(let text) = controller.pairing {
                    Label(text, systemImage: "exclamationmark.triangle.fill").foregroundStyle(.red)
                }
                Button(controller.hasPairingFile ? "Creane uno nuovo" : "Crea il file su questo iPhone") {
                    Task { await controller.createPairingFile() }
                }
                Button("Importa un file…") { importing = true }
                if let importError { Text(importError).foregroundStyle(.red) }
            }
        } header: {
            Text("1. File di pairing")
        } footer: {
            Text("Serve il Wi-Fi acceso e l'accesso alla rete locale. Il file resta su questo iPhone: non condividerlo.")
        }
    }

    private var setup: some View {
        Section {
            Button("Prepara") { Task { await controller.prepare() } }
                .disabled(!controller.hasPairingFile || isWorking)
            switch controller.phase {
            case .idle:
                EmptyView()
            case .working(let text):
                HStack(spacing: 12) { ProgressView(); Text(text) }
            case .ready(let text):
                Label(text, systemImage: "checkmark.circle.fill").foregroundStyle(.green)
            case .failed(let text):
                Label(text, systemImage: "exclamationmark.triangle.fill").foregroundStyle(.red)
            }
        } header: {
            Text("2. Prepara")
        } footer: {
            Text("Attiva prima il Wi-Fi e LocalDevVPN. Dopo ogni riavvio dell'iPhone premi di nuovo Prepara.")
        }
    }

    private var test: some View {
        Section {
            NavigationLink("Prova lo swipe") { TestView() }
        } header: {
            Text("3. Prova")
        } footer: {
            Text("Si apre una schermata che dopo due secondi deve chiudersi da sola.")
        }
    }

    private var triggers: some View {
        Section {
            Text("In Comandi Rapidi crea un comando con l'azione **Indietro** di questa app.")
            Text("**Pulsante sullo schermo:** Impostazioni → Accessibilità → Tocco → AssistiveTouch → Tocco singolo → il tuo comando. Tienilo sul bordo destro.")
            Text("**Retro dell'iPhone:** Impostazioni → Accessibilità → Tocco → Tocco posteriore → Doppio tocco → il tuo comando.")
        } header: {
            Text("4. Scegli come attivarlo")
        }
    }

    private var settings: some View {
        Section {
            Toggle("Sempre pronto in background", isOn: $keepAlive)
            Picker("Tieni aperto il collegamento", selection: $idle) {
                Text("15 secondi").tag(15)
                Text("1 minuto").tag(60)
                Text("5 minuti").tag(300)
            }
            VStack(alignment: .leading) {
                Text("Altezza dello swipe: \(Int(height * 100)) %")
                Slider(value: $height, in: 0.2...0.8)
            }
            TextField("Indirizzo del dispositivo", text: $host)
                .keyboardType(.decimalPad)
        } header: {
            Text("Impostazioni")
        } footer: {
            Text("Il primo gesto dopo una pausa è più lento, i successivi sono immediati. Tenere il collegamento aperto più a lungo consuma più batteria.")
        }
    }

    private var logSection: some View {
        Section("Registro") {
            Button("Copia il registro") { UIPasteboard.general.string = log.lines.joined(separator: "\n") }
            ForEach(Array(log.lines.suffix(30).reversed().enumerated()), id: \.offset) { _, line in
                Text(line).font(.caption.monospaced())
            }
        }
    }
}

/// Si chiude da sola se il gesto arriva davvero allo schermo.
struct TestView: View {
    @State private var message = "Non toccare lo schermo…"

    var body: some View {
        Text(message)
            .multilineTextAlignment(.center)
            .padding()
            .navigationTitle("Prova")
            .navigationBarTitleDisplayMode(.inline)
            .task {
                do {
                    try await Task.sleep(for: .seconds(2))
                    try await Controller.shared.back(.edgeSwipe)
                    try await Task.sleep(for: .seconds(2))
                    message = "Il gesto è stato inviato ma la schermata è ancora aperta: iOS lo ha ignorato. Copia il registro dalla pagina principale."
                } catch is CancellationError {
                    // La schermata si è chiusa: ha funzionato.
                } catch {
                    message = error.localizedDescription
                }
            }
    }
}
