import { colorScheme } from "nsh";

export const colors =
  colorScheme() === "dark"
    ? {
        page: "#101620",
        surface: "#1A2433",
        hero: "#172F51",
        surfaceTint: "#253448",
        sectionHeader: "#101620",
        border: "#344355",
        text: "#EFF4FC",
        textSecondary: "#C0CDE0",
        textMuted: "#A1B2C9",
        separator: "#304055",
        accent: "#79ABFF",
        accentStrong: "#94BBFF",
        accentSoft: "#213F69",
        success: "#66DFBA",
        successSoft: "#153F39",
        warning: "#FFC67A",
        warningSoft: "#49321C",
        danger: "#FFA29C",
        dangerSoft: "#4C262D",
        neutralSoft: "#28374B",
      }
    : {
        page: "#F2F5FA",
        surface: "#FFFFFF",
        hero: "#162E50",
        surfaceTint: "#EBF0F7",
        sectionHeader: "#F2F5FA",
        border: "#DDE5EF",
        text: "#11233D",
        textSecondary: "#435674",
        textMuted: "#60728B",
        separator: "#E3EAF3",
        accent: "#205DC6",
        accentStrong: "#174999",
        accentSoft: "#E4EEFF",
        success: "#087357",
        successSoft: "#DCF7EB",
        warning: "#965007",
        warningSoft: "#FFF0D9",
        danger: "#BA303C",
        dangerSoft: "#FFE9EA",
        neutralSoft: "#E9EFF6",
      };

export const radius = { panel: 18, control: 12 } as const;

export const inputStyle = {
  placeholderColor: colors.textMuted,
  paddingHorizontal: 14,
  paddingVertical: 12,
  borderRadius: radius.control,
  backgroundColor: colors.surfaceTint,
  color: colors.text,
  fontSize: 17,
} as const;

export const buttonStyle = {
  alignItems: "center",
  justifyContent: "center",
  borderRadius: radius.control,
  minHeight: 44,
  paddingVertical: 10,
  paddingHorizontal: 14,
} as const;

export const sectionStyle = {
  width: "100%",
  boxSizing: "border-box",
  paddingHorizontal: 16,
  marginTop: 18,
  gap: 8,
} as const;

export const sectionHeaderStyle = {
  width: "100%",
  boxSizing: "border-box",
  flexDirection: "row",
  alignItems: "center",
  gap: 8,
  paddingHorizontal: 2,
  paddingBottom: 2,
} as const;

export const sectionTitleStyle = {
  fontSize: 15,
  fontWeight: "600",
  letterSpacing: 0.2,
  color: colors.textSecondary,
} as const;

export const sectionSubtitleStyle = {
  fontSize: 13,
  lineHeight: 18,
  color: colors.textMuted,
} as const;

export const groupStyle = {
  width: "100%",
  boxSizing: "border-box",
  backgroundColor: colors.surface,
  borderRadius: radius.panel,
  paddingHorizontal: 16,
  paddingVertical: 14,
  gap: 14,
  overflow: "hidden",
} as const;

export const rowStyle = {
  width: "100%",
  boxSizing: "border-box",
  flexDirection: "row",
  alignItems: "center",
  justifyContent: "space-between",
  gap: 12,
  paddingHorizontal: 16,
  minHeight: 50,
  backgroundColor: colors.surface,
} as const;
