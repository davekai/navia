import Foundation
import Observation
import NaviaCoreFFI

// the equalizer's model is the core's (`navia_core::audio::eq_model`), so both apps keep the same values and JSON.
// this keeps where it's saved and how its numbers read. when off, `EqState.plan(for:)` is nil so the output stays
// bit-exact.

private let eqFixed = eqLimits()
let eqBands = eqFixed.bands.map(\.freq)
let eqBandLabels = eqFixed.bands.map(\.label)
let eqBandShort = eqFixed.bands.map(\.shortLabel)
let eqRange = eqFixed.range
let eqFreqMin = eqFixed.freqMin
let eqFreqMax = eqFixed.freqMax
let eqQMin = eqFixed.qMin
let eqQMax = eqFixed.qMax
let eqMaxFilters = Int(eqFixed.maxFilters)
let eqNameMax = Int(eqFixed.nameMax)
let eqOutputDefault = eqFixed.outputDefault
let eqBuiltInPresets: [(name: String, gains: [Double])] = NaviaCoreFFI.eqBuiltInPresets().map { ($0.name, $0.gains) }
let eqCompressorChoices = NaviaCoreFFI.eqCompressorPresets()
let eqReverbChoices = NaviaCoreFFI.eqReverbPresets()

extension EqFilter: @retroactive Identifiable {}

func clampGain(_ v: Double) -> Double { eqClampGain(gain: v) }
func clampFreq(_ f: Double) -> Double { eqClampFreq(freq: f) }
func freqToX(_ f: Double) -> Double { eqFreqToX(freq: f) }
func xToFreq(_ x: Double) -> Double { eqXToFreq(x: x) }
func gainToY(_ g: Double) -> Double { eqGainToY(gain: g) }
func yToGain(_ y: Double) -> Double { eqYToGain(y: y) }
func snapFreq(_ f: Double) -> Double { eqSnapFreq(freq: f) }
func snapGain(_ g: Double) -> Double { eqSnapGain(gain: g) }

/// `0`, or a signed value with one decimal and a real minus sign.
func formatDb(_ g: Double) -> String {
    if g == 0 { return "0" }
    return (g > 0 ? "+" : "\u{2212}") + fmtDec(abs(g), 1)
}

func formatFreq(_ f: Double) -> String {
    if f < 1000 { return "\(fmtInt(Int(f.rounded()))) Hz" }
    var digits = f < 10000 ? 2 : 1
    var text = String(format: "%.\(digits)f", f / 1000)
    while digits > 0, text.hasSuffix("0") { text.removeLast(); digits -= 1 }
    return "\(fmtDec(f / 1000, digits)) kHz"
}

func eqBalanceText(_ v: Double) -> String {
    if v == 0 { return L("Center") }
    return v < 0 ? L("{amount}% left", ["amount": fmtInt(Int(abs(v).rounded()))]) : L("{amount}% right", ["amount": fmtInt(Int(abs(v).rounded()))])
}

func eqProfileCurve(_ p: EqProfile) -> [EqCurvePoint] { eqProfileCurve(profile: p) }
func eqCorrectionCurve(_ c: EqCorrection) -> [EqCurvePoint] { eqCorrectionCurve(correction: c) }
func eqPeakLevel(_ p: EqProfile, correction: EqCorrection?) -> Double { eqPeakLevel(profile: p, correction: correction) }
func eqEmptiestFreq(_ filters: [EqFilter]) -> Double { eqEmptiestFreq(filters: filters) }
func eqHeadphoneName(fromPath path: String) -> String { eqHeadphoneName(path: path) }

struct EqImportError: Error { let message: String }

func parseAutoEq(name: String, text: String) -> Result<EqHeadphone, EqImportError> {
    do {
        return .success(try eqParseAutoeq(name: name, text: text))
    } catch AutoEqProblem.Preamp {
        return .failure(EqImportError(message: L("The preamp line isn't a number.")))
    } catch {
        return .failure(EqImportError(message: L("No filters were found. Pick an AutoEQ ParametricEQ.txt file.")))
    }
}

extension EqState {
    static var empty: EqState { eqStateFromJson(text: "") }

    var current: EqProfile {
        get { eqProfileFor(state: self, output: output) }
        set { profiles[output] = newValue }
    }

    mutating func newFilter(freq: Double) -> EqFilter {
        let made = eqWithNewFilter(state: self, freq: freq)
        self = made.state
        return made.filter
    }

    /// Gives the output a flat profile with its own filter ids on first use.
    mutating func ensureProfile() {
        if profiles[output] == nil { self = eqWithProfile(state: self) }
    }

    func correction(for profile: EqProfile, sampleMode: Bool) -> EqCorrection? {
        eqCorrection(state: self, profile: profile, sample: sampleMode)
    }

    func plan(for output: String, sampleMode: Bool) -> EqSettingsRow? {
        eqPlan(state: self, output: output, sample: sampleMode)
    }
}

/// The page's model, saved as the GPUI app's JSON under the `equalizer` default.
@Observable final class EqualizerStore {
    private(set) var state: EqState

    init() {
        state = eqStateFromJson(text: UserDefaults.standard.string(forKey: "equalizer") ?? "")
    }

    func update(_ change: (inout EqState) -> Void) {
        var next = state
        change(&next)
        state = next
    }

    /// Saves the settings. Sliders call this when a drag ends, not on every move.
    func save() {
        UserDefaults.standard.set(eqStateToJson(state: state), forKey: "equalizer")
    }

    /// the outputs here now, by id, so a settings file can match them on another computer.
    func noteOutputs(_ names: [String: String]) {
        let next = eqWithOutputs(state: state, names: names)
        guard next != state else { return }
        state = next
        save()
    }

    func updateAndSave(_ change: (inout EqState) -> Void) {
        update(change)
        save()
    }

    func summary(outputLabel: String) -> String {
        guard state.enabled else { return L("Off. Audio plays unprocessed.") }
        let p = state.current
        let name = (p.mode == .graphic ? p.preset : p.parametricPreset)
        return name.isEmpty ? L("On, using a custom curve for {output}.", ["output": outputLabel]) : L("On, using {name} for {output}.", ["name": L(name), "output": outputLabel])
    }
}
