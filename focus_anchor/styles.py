"""GTK3 CSS for Focus Anchor — calm dark high-contrast surfaces with generous breathing room."""

APP_CSS = """
window, .fa-surface {
    background-color: #13161B;
    color: #E8ECF1;
    font-family: "Inter", "Ubuntu", "Cantarell", sans-serif;
    font-size: 13px;
}

.hud-shell {
    background-color: #13161B;
    border: 1px solid #2A313D;
    border-radius: 12px;
    padding: 12px 16px;
}

.hud-shell.detour-chat {
    border-color: #F59E0B;
}

.hud-shell.detour-entertainment {
    border-color: #F43F5E;
}

.hud-title {
    font-size: 14px;
    font-weight: 700;
    color: #F8FAFC;
}

.hud-step {
    font-size: 12px;
    color: #94A3B8;
}

.hud-timer {
    font-family: "JetBrains Mono", "Ubuntu Mono", monospace;
    font-size: 14px;
    font-weight: 700;
    color: #38BDF8;
    padding: 2px 8px;
    border-radius: 6px;
    background-color: #1B2330;
}

.hud-timer.paused {
    color: #94A3B8;
    background-color: #1D2128;
}

.hud-timer.detour {
    color: #13161B;
    background-color: #F59E0B;
}

.hud-timer.danger {
    color: #FFFFFF;
    background-color: #F43F5E;
}

.hud-status-banner {
    font-size: 11px;
    color: #38BDF8;
}

.badge-support {
    background-color: #1E293B;
    color: #7DD3FC;
    border-radius: 5px;
    padding: 2px 7px;
    font-size: 11px;
    font-weight: 600;
}

.badge-major {
    background-color: #2E1F47;
    color: #D8B4FE;
    border-radius: 5px;
    padding: 2px 7px;
    font-size: 11px;
    font-weight: 600;
}

.badge-due {
    background-color: #3B2314;
    color: #FDBA74;
    border-radius: 5px;
    padding: 2px 7px;
    font-size: 11px;
    font-weight: 600;
}

.badge-stack {
    background-color: #3B2F12;
    color: #FCD34D;
    border-radius: 5px;
    padding: 2px 7px;
    font-size: 11px;
    font-weight: 600;
}

button.fa-btn {
    background-image: none;
    background-color: #1E242E;
    color: #E2E8F0;
    border: 1px solid #2E3645;
    border-radius: 7px;
    padding: 5px 10px;
    font-size: 12px;
    font-weight: 600;
    box-shadow: none;
}

button.fa-btn:hover {
    background-color: #28303E;
    border-color: #475569;
}

button.fa-btn-primary {
    background-image: none;
    background-color: #0284C7;
    color: #FFFFFF;
    border: 1px solid #0EA5E9;
    border-radius: 7px;
    padding: 7px 14px;
    font-weight: 700;
    box-shadow: none;
}

button.fa-btn-primary:hover {
    background-color: #0369A1;
}

button.fa-btn-done {
    background-image: none;
    background-color: #166534;
    color: #DCFCE7;
    border: 1px solid #22C55E;
    border-radius: 7px;
    padding: 5px 10px;
    font-weight: 700;
    box-shadow: none;
}

button.fa-btn-done:hover {
    background-color: #15803D;
}

button.fa-btn-warn {
    background-image: none;
    background-color: #78350F;
    color: #FEF3C7;
    border: 1px solid #F59E0B;
    border-radius: 7px;
    padding: 5px 10px;
    font-weight: 700;
    box-shadow: none;
}

button.fa-btn-warn:hover {
    background-color: #92400E;
}

button.fa-btn-ghost {
    background-image: none;
    background-color: transparent;
    color: #94A3B8;
    border: 1px solid transparent;
    border-radius: 6px;
    padding: 4px 8px;
    box-shadow: none;
}

button.fa-btn-ghost:hover {
    background-color: #1E242E;
    color: #F8FAFC;
}

.card-row {
    background-color: #1A1F27;
    border: 1px solid #272E3B;
    border-radius: 10px;
    padding: 12px 14px;
}

.card-row.active-row {
    border-color: #0EA5E9;
    background-color: #17212E;
}

.card-row.waiting-row {
    opacity: 0.68;
    background-color: #151920;
    border-style: dashed;
    border-color: #2A3240;
}

.waiting-divider {
    color: #94A3B8;
    font-size: 11.5px;
    font-weight: 700;
    padding: 6px 2px 2px 2px;
}

.overlay-shell {
    background-color: #13161B;
    border: 2px solid #F59E0B;
    border-radius: 14px;
    padding: 22px 24px;
}

.overlay-shell.entertainment {
    border-color: #F43F5E;
}

.overlay-heading {
    font-size: 17px;
    font-weight: 800;
    color: #F8FAFC;
}

.overlay-sub {
    font-size: 13px;
    color: #CBD5E1;
}

.overlay-task-box {
    background-color: #1A212D;
    border: 1px solid #2E3A4D;
    border-radius: 10px;
    padding: 14px 16px;
}

entry {
    background-color: #1A1F27;
    color: #F8FAFC;
    border: 1px solid #334155;
    border-radius: 8px;
    padding: 8px 10px;
    caret-color: #38BDF8;
}

entry:focus {
    border-color: #38BDF8;
}

notebook > header {
    background-color: #13161B;
    border-bottom: 1px solid #272E3B;
}

notebook > header tab {
    padding: 8px 16px;
    color: #94A3B8;
}

notebook > header tab:checked {
    color: #38BDF8;
    border-bottom: 2px solid #38BDF8;
}

.muted-text {
    color: #94A3B8;
    font-size: 12px;
}

.section-title {
    font-size: 15px;
    font-weight: 700;
    color: #F8FAFC;
}

.pet-bubble {
    background-color: #13161B;
    border: 1px solid #38BDF8;
    border-radius: 12px;
    padding: 10px 12px;
}

.pet-stack-card {
    background-color: rgba(19, 22, 27, 0.95);
    border: 1px solid #2A3444;
    border-left: 3px solid #38BDF8;
    border-radius: 9px;
    padding: 7px 10px;
}

.pet-stack-card.running {
    border-left-color: #38BDF8;
}

.pet-stack-card.done {
    border-left-color: #22C55E;
}

.pet-stack-card.error {
    border-left-color: #F43F5E;
}

.pet-stack-card.info {
    border-left-color: #94A3B8;
}

.pet-stack-title {
    font-size: 12px;
    font-weight: 600;
    color: #F1F5F9;
}

.pet-stack-sub {
    font-size: 11px;
    color: #94A3B8;
}

button.pet-card-open {
    background-image: none;
    background-color: transparent;
    border: none;
    padding: 0;
    box-shadow: none;
}

button.pet-card-open:hover .pet-stack-title {
    color: #38BDF8;
}

button.pet-card-dismiss {
    background-image: none;
    background-color: transparent;
    color: #64748B;
    border: none;
    padding: 0 4px;
    font-size: 12px;
    font-weight: 700;
    box-shadow: none;
}

button.pet-card-dismiss:hover {
    color: #F8FAFC;
}

.pet-deck-peek-1 {
    background-color: rgba(25, 30, 38, 0.88);
    border: 1px solid #263040;
    border-top: none;
    border-radius: 0 0 8px 8px;
    min-height: 5px;
    margin-left: 8px;
    margin-right: 8px;
}

.pet-deck-peek-2 {
    background-color: rgba(20, 24, 31, 0.75);
    border: 1px solid #1E2633;
    border-top: none;
    border-radius: 0 0 7px 7px;
    min-height: 4px;
    margin-left: 16px;
    margin-right: 16px;
}

.pet-stack-count {
    background-color: #1E293B;
    color: #93C5FD;
    border-radius: 999px;
    padding: 1px 7px;
    font-size: 10.5px;
    font-weight: 700;
}

.thread-chip {
    background-color: #162231;
    border: 1px solid #263A52;
    border-radius: 6px;
    padding: 2px 6px;
}

button.thread-chip-open {
    background-image: none;
    background-color: transparent;
    color: #93C5FD;
    border: none;
    padding: 1px 4px;
    font-size: 11.5px;
    font-weight: 600;
    box-shadow: none;
}

button.thread-chip-open:hover {
    color: #E0F2FE;
}

.subtask-row {
    background-color: #151A22;
    border: 1px solid #242C39;
    border-radius: 6px;
    padding: 3px 8px;
}

.subtask-done {
    color: #64748B;
}

.task-desc {
    font-size: 12px;
    color: #CBD5E1;
}

textview, textview text {
    background-color: #1A1F27;
    color: #F8FAFC;
    caret-color: #38BDF8;
}

.desc-frame {
    border: 1px solid #334155;
    border-radius: 8px;
    padding: 4px;
    background-color: #1A1F27;
}

.done-notes-box {
    background-color: #141B24;
    border: 1px solid #243244;
    border-left: 3px solid #22C55E;
    border-radius: 7px;
    padding: 8px 10px;
}

window.pet-transparent {
    background-color: rgba(0, 0, 0, 0);
    background-image: none;
    border: none;
    box-shadow: none;
}
"""
