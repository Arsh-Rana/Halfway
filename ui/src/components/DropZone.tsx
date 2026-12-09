import React, { useRef, useState } from "react";
import { Archive, FolderOpen } from "lucide-react";
import { STRINGS } from "../strings";
import { Button } from "./Button";

export interface MagicDetection {
  type: string;
  isArchive: boolean;
  canExtract: boolean;
  rejectionReason: string | null;
}

const ARCHIVE_EXTENSIONS = new Set([
  "zip",
  "zipx",
  "fold",
  "7z",
  "rar",
  "rev",
  "gz",
  "tgz",
  "zst",
  "tzst",
  "cab",
  "lzh",
  "arj",
  "arc",
  "zoo",
  "pak",
  "sit",
  "sitx",
  "ace",
  "pea",
  "dar",
  "wim",
  "uha",
]);

function startsWithBytes(buf: Uint8Array, sig: number[], offset = 0): boolean {
  if (buf.length < offset + sig.length) return false;
  for (let i = 0; i < sig.length; i += 1) {
    if (buf[offset + i] !== sig[i]) return false;
  }
  return true;
}

function startsWithAscii(buf: Uint8Array, text: string, offset = 0): boolean {
  if (buf.length < offset + text.length) return false;
  for (let i = 0; i < text.length; i += 1) {
    if (buf[offset + i] !== text.charCodeAt(i)) return false;
  }
  return true;
}

export function detectMagicFromBytes(buf: Uint8Array, fileName: string, size: number): MagicDetection {
  if (size === 0) {
    return {
      type: "Empty",
      isArchive: false,
      canExtract: false,
      rejectionReason: "File is empty (0 bytes)",
    };
  }
  if (startsWithAscii(buf, "FOLD\x01")) {
    return { type: "Fold", isArchive: true, canExtract: true, rejectionReason: null };
  }
  if (startsWithBytes(buf, [0x50, 0x4b, 0x03, 0x04]) || startsWithBytes(buf, [0x50, 0x4b, 0x05, 0x06])) {
    return { type: "Zip", isArchive: true, canExtract: true, rejectionReason: null };
  }
  if (startsWithBytes(buf, [0x37, 0x7a, 0xbc, 0xaf, 0x27, 0x1c])) {
    return { type: "SevenZ", isArchive: true, canExtract: true, rejectionReason: null };
  }
  if (startsWithBytes(buf, [0x52, 0x61, 0x72, 0x21, 0x1a, 0x07])) {
    return { type: "Rar", isArchive: true, canExtract: true, rejectionReason: null };
  }
  if (startsWithBytes(buf, [0x52, 0x45, 0x56, 0x00])) {
    return {
      type: "RarRecoveryVolume",
      isArchive: true,
      canExtract: false,
      rejectionReason: "Recovery volume (.rev), used to repair missing RAR volumes",
    };
  }
  if (startsWithBytes(buf, [0x1f, 0x8b])) {
    return { type: "TarGz", isArchive: true, canExtract: true, rejectionReason: null };
  }
  if (startsWithBytes(buf, [0x28, 0xb5, 0x2f, 0xfd])) {
    return { type: "TarZst", isArchive: true, canExtract: true, rejectionReason: null };
  }
  if (startsWithAscii(buf, "MSCF")) {
    return { type: "Cab", isArchive: true, canExtract: true, rejectionReason: null };
  }
  if (startsWithAscii(buf, "MSWIM\0\0\0")) {
    return { type: "Wim", isArchive: true, canExtract: true, rejectionReason: null };
  }
  if (startsWithBytes(buf, [0x60, 0xea])) {
    return { type: "Arj", isArchive: true, canExtract: true, rejectionReason: null };
  }
  if (startsWithAscii(buf, "-lh", 2) || startsWithAscii(buf, "-lz", 2)) {
    return { type: "Lzh", isArchive: true, canExtract: true, rejectionReason: null };
  }
  if (startsWithAscii(buf, "ZOO ")) {
    return { type: "Zoo", isArchive: true, canExtract: true, rejectionReason: null };
  }
  if (startsWithAscii(buf, "**ACE**", 7)) {
    return { type: "Ace", isArchive: true, canExtract: true, rejectionReason: null };
  }
  if (startsWithAscii(buf, "PACK")) {
    return { type: "GamePak", isArchive: true, canExtract: true, rejectionReason: null };
  }
  if (buf.length >= 2 && buf[0] === 0x1a && buf[1] <= 0x1f) {
    return { type: "Arc", isArchive: true, canExtract: true, rejectionReason: null };
  }
  if (startsWithAscii(buf, "SIT!")) {
    return { type: "Sit", isArchive: true, canExtract: true, rejectionReason: null };
  }
  if (startsWithAscii(buf, "StuffIt!")) {
    return { type: "Sitx", isArchive: true, canExtract: true, rejectionReason: null };
  }
  if (startsWithAscii(buf, "UHA")) {
    return {
      type: "Uha",
      isArchive: true,
      canExtract: false,
      rejectionReason: "Unsupported: no maintained open decoder for .uha",
    };
  }
  if (startsWithAscii(buf, "PEA\0")) {
    return { type: "Pea", isArchive: true, canExtract: true, rejectionReason: null };
  }

  const ext = fileName.split(".").pop()?.toLowerCase() ?? "";
  if (ARCHIVE_EXTENSIONS.has(ext)) {
    return {
      type: "Unknown",
      isArchive: true,
      canExtract: false,
      rejectionReason: "Unrecognized magic bytes (not a valid archive)",
    };
  }
  return { type: "Raw file", isArchive: false, canExtract: false, rejectionReason: null };
}

export interface DropZoneProps {
  direction?: "extract" | "compress";
  onFilesSelected: (files: FileList, intent?: "extract" | "compress") => void;
  onPickExtractArchive?: () => void;
  onPickCompressFolder?: () => void;
  onPickCompressFiles?: () => void;
  externalDragOver?: boolean;
  disabled?: boolean;
  className?: string;
}

export function DropZone({
  direction = "extract",
  onFilesSelected,
  onPickExtractArchive,
  onPickCompressFolder,
  onPickCompressFiles,
  externalDragOver = false,
  disabled = false,
  className = "",
}: DropZoneProps) {
  const [localDragOver, setLocalDragOver] = useState(false);
  const archiveInputRef = useRef<HTMLInputElement>(null);
  const compressInputRef = useRef<HTMLInputElement>(null);

  const isDragOver = localDragOver || externalDragOver;

  function handleDragOver(e: React.DragEvent<HTMLDivElement>) {
    e.preventDefault();
    if (!disabled && !localDragOver) {
      setLocalDragOver(true);
    }
  }

  function handleDragLeave(e: React.DragEvent<HTMLDivElement>) {
    if (!e.currentTarget.contains(e.relatedTarget as Node | null)) {
      setLocalDragOver(false);
    }
  }

  function handleDrop(e: React.DragEvent<HTMLDivElement>) {
    e.preventDefault();
    setLocalDragOver(false);
    if (disabled) return;
    if (e.dataTransfer.files && e.dataTransfer.files.length > 0) {
      onFilesSelected(e.dataTransfer.files);
    }
  }

  return (
    <div
      className={`fold-dropzone ${isDragOver ? "fold-dropzone--active" : ""} ${className}`.trim()}
      onDragOver={handleDragOver}
      onDragLeave={handleDragLeave}
      onDrop={handleDrop}
    >
      <p className="fold-dropzone__prompt">
        {direction === "extract" ? STRINGS.home.openPrompt : STRINGS.home.compressPrompt}
      </p>
      <div className="row wrap">
        {direction === "extract" ? (
          <Button
            size="sm"
            variant="primary"
            disabled={disabled}
            icon={<FolderOpen size={16} strokeWidth={1.5} />}
            onClick={() =>
              onPickExtractArchive ? onPickExtractArchive() : archiveInputRef.current?.click()
            }
          >
            {STRINGS.home.selectCompressedFile}
          </Button>
        ) : (
          <>
            <Button
              size="sm"
              variant="primary"
              disabled={disabled}
              icon={<FolderOpen size={16} strokeWidth={1.5} />}
              onClick={() =>
                onPickCompressFolder ? onPickCompressFolder() : compressInputRef.current?.click()
              }
            >
              {STRINGS.home.selectFolder}
            </Button>
            <Button
              size="sm"
              disabled={disabled}
              icon={<Archive size={16} strokeWidth={1.5} />}
              onClick={() =>
                onPickCompressFiles ? onPickCompressFiles() : compressInputRef.current?.click()
              }
            >
              {STRINGS.home.selectFiles}
            </Button>
          </>
        )}
      </div>

      <input
        ref={archiveInputRef}
        type="file"
        hidden
        accept=".zip,.fold,.7z,.rar,.tar,.gz,.tgz,.zst,.tzst,.cab,.uha"
        onChange={(e) => {
          if (e.target.files && e.target.files.length > 0) {
            onFilesSelected(e.target.files, "extract");
            e.target.value = "";
          }
        }}
      />
      <input
        ref={compressInputRef}
        type="file"
        hidden
        multiple
        onChange={(e) => {
          if (e.target.files && e.target.files.length > 0) {
            onFilesSelected(e.target.files, "compress");
            e.target.value = "";
          }
        }}
      />
    </div>
  );
}
