// AVPN for iPhone: the shared interface in a web view, plus the few things a
// page cannot do itself. The VPN is run by Orbot or OpenVPN Connect, because
// Apple gives VPN rights only to apps signed with a paid developer account.
import UIKit
import WebKit

/// Everything the page may download. Nothing else leaves the app.
private let sources: Set<String> = [
    "https://www.vpngate.net/api/iphone/", "https://check.torproject.org/torbulkexitlist",
    "https://1.1.1.1/cdn-cgi/trace", "https://www.cloudflare.com/cdn-cgi/trace",
]
private let maxBytes = 8 * 1024 * 1024

/// Other apps the page may open.
private func mayOpen(_ u: URL) -> Bool {
    switch u.scheme {
    case "https": return (u.host == "orbot.app" && u.path.hasPrefix("/rc/")) || (u.host == "apps.apple.com" && u.path.hasPrefix("/app/"))
    case "shortcuts": return true
    default: return false
    }
}

struct Failure: LocalizedError { let errorDescription: String?; init(_ s: String) { errorDescription = s } }

final class NoRedirect: NSObject, URLSessionTaskDelegate {
    func urlSession(_ s: URLSession, task: URLSessionTask, willPerformHTTPRedirection r: HTTPURLResponse, newRequest: URLRequest, completionHandler: @escaping (URLRequest?) -> Void) { completionHandler(nil) }
}

/// A new session each time: a kept connection would go on using the old route after the VPN changes.
private func download(_ text: String) async throws -> String {
    guard sources.contains(text), let url = URL(string: text) else { throw Failure("not allowed") }
    let c = URLSessionConfiguration.ephemeral
    c.timeoutIntervalForRequest = 15; c.timeoutIntervalForResource = 30
    c.requestCachePolicy = .reloadIgnoringLocalCacheData
    let s = URLSession(configuration: c, delegate: NoRedirect(), delegateQueue: nil)
    defer { s.finishTasksAndInvalidate() }
    #if DEBUG
    print("ask \(url.host ?? "")")
    #endif
    let (file, res) = try await s.download(from: url)
    defer { try? FileManager.default.removeItem(at: file) }
    let size = (try FileManager.default.attributesOfItem(atPath: file.path)[.size] as? Int) ?? 0
    guard (res as? HTTPURLResponse)?.statusCode == 200, size <= maxBytes else { throw Failure("bad answer") }
    #if DEBUG
    print("get \(url.host ?? "") \(size) bytes")
    #endif
    return String(decoding: try Data(contentsOf: file), as: UTF8.self)
}

/// Serves the bundled interface as avpn://app/...
final class Files: NSObject, WKURLSchemeHandler {
    private let root = Bundle.main.resourceURL!.appendingPathComponent("ui").standardizedFileURL
    private let types = ["html": "text/html", "js": "text/javascript", "css": "text/css", "svg": "image/svg+xml", "png": "image/png", "webmanifest": "application/manifest+json"]
    func webView(_ w: WKWebView, start task: WKURLSchemeTask) {
        let url = task.request.url!, path = url.path == "/" || url.path.isEmpty ? "index.html" : String(url.path.dropFirst())
        let file = root.appendingPathComponent(path).standardizedFileURL
        guard file.path.hasPrefix(root.path + "/"), let data = try? Data(contentsOf: file) else { task.didFailWithError(URLError(.fileDoesNotExist)); return }
        let head = ["Content-Type": types[file.pathExtension] ?? "application/octet-stream", "Content-Length": String(data.count), "Cache-Control": "no-store",
            "Content-Security-Policy": "default-src 'none'; script-src avpn:; style-src avpn: 'unsafe-inline'; img-src avpn: data:; manifest-src avpn:; base-uri 'none'; form-action 'none'"]
        task.didReceive(HTTPURLResponse(url: url, statusCode: 200, httpVersion: "HTTP/1.1", headerFields: head)!)
        task.didReceive(data); task.didFinish()
    }
    func webView(_ w: WKWebView, stop task: WKURLSchemeTask) {}
}

final class Main: UIViewController, WKNavigationDelegate, WKScriptMessageHandlerWithReply {
    private var web: WKWebView!
    override var preferredStatusBarStyle: UIStatusBarStyle { .lightContent }
    override func viewDidLoad() {
        super.viewDidLoad()
        let dark = UIColor(red: 7 / 255, green: 16 / 255, blue: 31 / 255, alpha: 1)
        let c = WKWebViewConfiguration()
        c.setURLSchemeHandler(Files(), forURLScheme: "avpn")
        c.userContentController.addScriptMessageHandler(self, contentWorld: .page, name: "avpn")
        web = WKWebView(frame: view.bounds, configuration: c)
        web.autoresizingMask = [.flexibleWidth, .flexibleHeight]
        web.navigationDelegate = self
        web.isOpaque = false; web.backgroundColor = dark; view.backgroundColor = dark
        web.scrollView.contentInsetAdjustmentBehavior = .never
        web.scrollView.bounces = false
        web.allowsLinkPreview = false
        view.addSubview(web)
        web.load(URLRequest(url: URL(string: "avpn://app/index.html")!))
        #if DEBUG
        if let js = ProcessInfo.processInfo.environment["AVPN_JS"] {
            DispatchQueue.main.asyncAfter(deadline: .now() + 12) { self.web.evaluateJavaScript(js) { r, e in print("js", r ?? "nil", e.map { "\($0)" } ?? "ok") } }
        }
        #endif
    }

    /// The page itself never leaves the bundle; known apps are opened outside.
    func webView(_ w: WKWebView, decidePolicyFor a: WKNavigationAction, decisionHandler: @escaping (WKNavigationActionPolicy) -> Void) {
        guard let u = a.request.url else { return decisionHandler(.cancel) }
        if u.scheme == "avpn" && u.host == "app" { return decisionHandler(.allow) }
        if mayOpen(u) { UIApplication.shared.open(u) }
        decisionHandler(.cancel)
    }
    /// iOS may drop the page to save memory while another app is in front.
    func webViewWebContentProcessDidTerminate(_ w: WKWebView) { w.reload() }

    func userContentController(_ c: WKUserContentController, didReceive m: WKScriptMessage, replyHandler: @escaping (Any?, String?) -> Void) {
        guard m.frameInfo.isMainFrame, let b = m.body as? [String: String] else { return replyHandler(nil, "bad request") }
        switch b["op"] {
        case "get":
            Task { @MainActor in
                do { replyHandler(try await download(b["url"] ?? ""), nil) } catch {
                    #if DEBUG
                    print("failed \(b["url"] ?? "") \(error)".prefix(400))
                    #endif
                    replyHandler(nil, error.localizedDescription)
                }
            }
        case "share":
            guard let name = b["name"], name.range(of: "^AVPN-[A-Z]{2}\\.ovpn$", options: .regularExpression) != nil, let text = b["text"] else { return replyHandler(nil, "bad file") }
            let file = FileManager.default.temporaryDirectory.appendingPathComponent(name)
            do { try text.write(to: file, atomically: true, encoding: .utf8) } catch { return replyHandler(nil, "could not save the file") }
            let s = UIActivityViewController(activityItems: [file], applicationActivities: nil)
            s.popoverPresentationController?.sourceView = view
            s.popoverPresentationController?.sourceRect = CGRect(x: view.bounds.midX, y: view.bounds.midY, width: 1, height: 1)
            present(s, animated: true) { replyHandler(true, nil) }
        default: replyHandler(nil, "unknown request")
        }
    }
}

@main
final class App: UIResponder, UIApplicationDelegate {
    var window: UIWindow?
    func application(_ a: UIApplication, didFinishLaunchingWithOptions o: [UIApplication.LaunchOptionsKey: Any]?) -> Bool {
        #if DEBUG
        setvbuf(stdout, nil, _IONBF, 0)
        #endif
        window = UIWindow(frame: UIScreen.main.bounds)
        window?.rootViewController = Main()
        window?.makeKeyAndVisible()
        return true
    }
}
