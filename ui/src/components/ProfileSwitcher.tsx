import { useState } from "react";
import { Plus, Trash2, Check, X } from "lucide-react";
import { Profile } from "../types";
import { STRINGS } from "../strings";
import { Button } from "./Button";

const PROFILE_COLORS = ["#0B6B56", "#2563EB", "#D97706", "#7C3AED", "#DB2777"];

export interface ProfileSwitcherProps {
  profiles: Profile[];
  activeProfileId: string;
  showOnboarding: boolean;
  onSelectProfile: (id: string) => void;
  onCreateProfile: (name: string, color: string) => void;
  onRenameProfile: (id: string, name: string) => void;
  onDeleteProfile: (id: string) => void;
  onDismissOnboarding: () => void;
}

export function ProfileSwitcher({
  profiles,
  activeProfileId,
  showOnboarding,
  onSelectProfile,
  onCreateProfile,
  onRenameProfile,
  onDeleteProfile,
  onDismissOnboarding,
}: ProfileSwitcherProps) {
  const [open, setOpen] = useState(false);
  const [newName, setNewName] = useState("");
  const [newColor, setNewColor] = useState(PROFILE_COLORS[0]);
  const [renamingId, setRenamingId] = useState<string | null>(null);
  const [renameText, setRenameText] = useState("");
  const [confirmDelete, setConfirmDelete] = useState<Profile | null>(null);

  const active = profiles.find((p) => p.id === activeProfileId) ?? profiles[0];
  const modalVisible = open || showOnboarding;

  function handleAdd() {
    const trimmed = newName.trim();
    if (!trimmed) return;
    onCreateProfile(trimmed, newColor);
    setNewName("");
    if (showOnboarding) {
      onDismissOnboarding();
    }
    setOpen(false);
  }

  return (
    <>
      <button
        type="button"
        className="profile-pill"
        aria-label={STRINGS.profiles.switchAria}
        onClick={() => setOpen(true)}
      >
        <span
          className="profile-pill__dot"
          style={{ backgroundColor: active?.color ?? "#0B6B56" }}
          aria-hidden="true"
        >
          {active?.avatar ?? "J"}
        </span>
        <span className="profile-pill__name">{active?.name ?? STRINGS.profiles.justMe}</span>
      </button>

      {modalVisible && (
        <div className="profile-backdrop" role="dialog" aria-modal="true" aria-label={STRINGS.profiles.whoUsing}>
          <div className="profile-sheet">
            <div className="profile-sheet__head">
              <div>
                <h2>{STRINGS.profiles.whoUsing}</h2>
                <p className="body-sm">{STRINGS.profiles.whoSubtitle}</p>
              </div>
              {!showOnboarding && (
                <button
                  type="button"
                  className="icon-close-btn"
                  aria-label={STRINGS.home.dismiss}
                  onClick={() => {
                    setConfirmDelete(null);
                    setOpen(false);
                  }}
                >
                  <X size={18} />
                </button>
              )}
            </div>

            {confirmDelete ? (
              <div className="profile-confirm">
                <h3>{STRINGS.profiles.deleteConfirmTitle(confirmDelete.name)}</h3>
                <p className="body-sm">{STRINGS.profiles.deleteConfirmBody}</p>
                <div className="row wrap">
                  <Button size="sm" onClick={() => setConfirmDelete(null)}>
                    {STRINGS.profiles.cancel}
                  </Button>
                  <Button
                    size="sm"
                    variant="destructive"
                    onClick={() => {
                      onDeleteProfile(confirmDelete.id);
                      setConfirmDelete(null);
                    }}
                  >
                    {STRINGS.profiles.deleteBtn}
                  </Button>
                </div>
              </div>
            ) : (
              <>
                <div className="profile-list">
                  {profiles.map((p) => {
                    const isActive = p.id === activeProfileId;
                    const isRenaming = renamingId === p.id;
                    return (
                      <div key={p.id} className={`profile-row ${isActive ? "profile-row--active" : ""}`}>
                        {isRenaming ? (
                          <div className="row" style={{ flex: 1 }}>
                            <input
                              type="text"
                              className="input"
                              value={renameText}
                              onChange={(e) => setRenameText(e.target.value)}
                              aria-label={STRINGS.profiles.rename}
                            />
                            <Button
                              size="sm"
                              variant="primary"
                              icon={<Check size={14} />}
                              onClick={() => {
                                if (renameText.trim()) {
                                  onRenameProfile(p.id, renameText.trim());
                                }
                                setRenamingId(null);
                              }}
                            >
                              {STRINGS.profiles.save}
                            </Button>
                          </div>
                        ) : (
                          <>
                            <button
                              type="button"
                              className="profile-row__select"
                              onClick={() => {
                                onSelectProfile(p.id);
                                if (showOnboarding) onDismissOnboarding();
                                setOpen(false);
                              }}
                            >
                              <span
                                className="profile-pill__dot"
                                style={{ backgroundColor: p.color }}
                                aria-hidden="true"
                              >
                                {p.avatar}
                              </span>
                              <span>{p.name}</span>
                            </button>
                            <div className="row">
                              <Button
                                size="sm"
                                variant="ghost"
                                onClick={() => {
                                  setRenamingId(p.id);
                                  setRenameText(p.name);
                                }}
                              >
                                {STRINGS.profiles.rename}
                              </Button>
                              {profiles.length > 1 && (
                                <Button
                                  size="sm"
                                  variant="ghost"
                                  aria-label={`${STRINGS.profiles.deleteBtn} ${p.name}`}
                                  icon={<Trash2 size={14} />}
                                  onClick={() => setConfirmDelete(p)}
                                />
                              )}
                            </div>
                          </>
                        )}
                      </div>
                    );
                  })}
                </div>

                <div className="profile-add">
                  <div className="row">
                    <input
                      type="text"
                      className="input"
                      placeholder={STRINGS.profiles.newNamePlaceholder}
                      value={newName}
                      onChange={(e) => setNewName(e.target.value)}
                      onKeyDown={(e) => {
                        if (e.key === "Enter") handleAdd();
                      }}
                    />
                    <Button size="sm" variant="primary" icon={<Plus size={14} />} onClick={handleAdd}>
                      {STRINGS.profiles.addProfile}
                    </Button>
                  </div>
                  <div className="profile-colors">
                    {PROFILE_COLORS.map((c) => (
                      <button
                        key={c}
                        type="button"
                        className={`profile-color-btn ${newColor === c ? "profile-color-btn--active" : ""}`}
                        style={{ backgroundColor: c }}
                        aria-label={`Color ${c}`}
                        onClick={() => setNewColor(c)}
                      />
                    ))}
                  </div>
                </div>

                {showOnboarding && (
                  <div className="profile-skip">
                    <Button
                      size="sm"
                      variant="primary"
                      onClick={() => {
                        onDismissOnboarding();
                        setOpen(false);
                      }}
                    >
                      {STRINGS.profiles.justMe}
                    </Button>
                  </div>
                )}
              </>
            )}
          </div>
        </div>
      )}
    </>
  );
}
