// swift-tools-version: 6.0
import PackageDescription

let package = Package(
    name: "OxiumIOSDaemon",
    platforms: [.iOS(.v16), .macOS(.v14)],
    products: [
        .library(name: "OxiumIOSDaemon", targets: ["OxiumIOSDaemon"]),
    ],
    targets: [
        .target(name: "OxiumIOSDaemon"),
    ]
)
