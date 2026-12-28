import SwiftUI
import UIKit.UIGestureRecognizerSubclass

/// Si chiude da sola se il gesto arriva davvero allo schermo. Prova i metodi uno alla volta e tiene quello buono.
struct TestView: View {
    @State private var message = "Non toccare lo schermo…"

    var body: some View {
        VStack(spacing: 16) {
            Text(message).multilineTextAlignment(.center)
        }
        .padding()
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .background(TouchMonitor())
        .navigationTitle("Prova")
        .navigationBarTitleDisplayMode(.inline)
        .task { await run() }
    }

    private func run() async {
        var failure: String?
        for variant in 0..<Engine.variants {
            do {
                try await Task.sleep(for: .seconds(variant == 0 ? 1.5 : 0.8))
            } catch {
                // Chiusa in ritardo dal metodo precedente, oppure a mano prima di cominciare.
                if variant > 0, failure == nil { Controller.shared.keep(variant: variant - 1) }
                return
            }
            message = "Metodo \(variant + 1) di \(Engine.variants)\nNon toccare lo schermo…"
            do {
                try await Controller.shared.back(.edgeSwipe, variant: variant)
                try await Task.sleep(for: .seconds(1.2))
            } catch is CancellationError {
                // La schermata si è chiusa subito dopo il gesto: ha funzionato.
                Controller.shared.keep(variant: variant)
                return
            } catch {
                failure = error.localizedDescription
            }
        }
        message = "Nessun metodo ha chiuso la schermata. Torna indietro e copia il registro."
            + (failure.map { "\n\nUltimo errore: \($0)" } ?? "")
        Log.shared.add("prova non riuscita con nessun metodo")
    }
}

/// Scrive nel registro i tocchi che arrivano davvero all'app, senza interferire con gli altri gesti.
private struct TouchMonitor: UIViewRepresentable {
    func makeUIView(context: Context) -> UIView { MonitorView() }
    func updateUIView(_ uiView: UIView, context: Context) {}

    private final class MonitorView: UIView {
        private let observer = TouchObserver()

        override func willMove(toWindow newWindow: UIWindow?) {
            super.willMove(toWindow: newWindow)
            observer.view?.removeGestureRecognizer(observer)
            newWindow?.addGestureRecognizer(observer)
        }
    }
}

private final class TouchObserver: UIGestureRecognizer {
    private var start: (point: CGPoint, time: TimeInterval)?
    private var last = CGPoint.zero
    private var moves = 0

    init() {
        super.init(target: nil, action: nil)
        cancelsTouchesInView = false
        delaysTouchesBegan = false
        delaysTouchesEnded = false
    }

    override func canPrevent(_ preventedGestureRecognizer: UIGestureRecognizer) -> Bool { false }
    override func canBePrevented(by preventingGestureRecognizer: UIGestureRecognizer) -> Bool { false }

    override func touchesBegan(_ touches: Set<UITouch>, with event: UIEvent) {
        guard start == nil, let touch = touches.first else { return }
        last = touch.location(in: view)
        start = (last, touch.timestamp)
        moves = 0
    }

    override func touchesMoved(_ touches: Set<UITouch>, with event: UIEvent) {
        guard let touch = touches.first else { return }
        last = touch.location(in: view)
        moves += 1
    }

    override func touchesEnded(_ touches: Set<UITouch>, with event: UIEvent) { finish(touches, "fine") }
    override func touchesCancelled(_ touches: Set<UITouch>, with event: UIEvent) { finish(touches, "annullato") }

    private func finish(_ touches: Set<UITouch>, _ how: String) {
        if let start, let touch = touches.first {
            let duration = Int((touch.timestamp - start.time) * 1000)
            Log.shared.add("tocco ricevuto: da \(text(start.point)) a \(text(last)), \(moves) movimenti, \(duration) ms, \(how)")
        }
        start = nil
        state = .failed
    }

    private func text(_ point: CGPoint) -> String { "(\(Int(point.x)), \(Int(point.y)))" }
}
