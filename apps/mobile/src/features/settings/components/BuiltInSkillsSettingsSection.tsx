import {
  resolveProjectBuiltInSkillEnabled,
  type BuiltInSkillName,
  type EnvironmentId,
  type ServerSettingsPatch,
} from "@goat2/contracts";
import { useState } from "react";
import { View } from "react-native";

import { AppText as Text } from "../../../components/ui/AppText";
import { useSafeGT, type SafeGTFn } from "../../../i18n/safeGT";
import {
  planMobileBuiltInSkillProjectPatch,
  planMobileBuiltInSkillToggle,
  type ScopedMobileSettingsTarget,
} from "../settings-scoped-server";
import { SettingsChoiceRow } from "./SettingsChoiceRow";
import { SettingsDisclosure } from "./SettingsMotion";
import { SettingsSection } from "./SettingsSection";
import { SettingsSwitchRow } from "./SettingsSwitchRow";

function localizedSkill(name: BuiltInSkillName, gt: SafeGTFn) {
  if (name === "goat-discipline") {
    return {
      name,
      title: gt("Development discipline skill"),
      compactSubtitle: gt("$goat-discipline · Code-change guidance"),
      fullDescription: gt(
        "Built in. On a turn whose message names $goat-discipline, agents get GOAT's longer guidance for code changes. Off keeps it out of the $ menu and out of turns.",
      ),
      projectDescription: gt("Load it in this project when a message names $goat-discipline."),
    };
  }
  return {
    name,
    title: gt("GOAT Docs skill"),
    compactSubtitle: gt("$goat-docs · GOAT user guide answers"),
    fullDescription: gt(
      "Built in. On a turn whose message names $goat-docs, agents answer questions about GOAT from its user guides and cite them. Off keeps it out of the $ menu and out of turns.",
    ),
    projectDescription: gt("Load it in this project when a message names $goat-docs."),
  };
}

export function BuiltInSkillsSettingsSection(props: {
  readonly skillNames: ReadonlyArray<BuiltInSkillName>;
  readonly targets: ReadonlyArray<ScopedMobileSettingsTarget>;
  readonly projectSelected: boolean;
  readonly disabled: boolean;
  readonly writeEach: (
    writes: ReadonlyArray<{
      readonly environmentId: EnvironmentId;
      readonly patch: ServerSettingsPatch;
    }>,
  ) => void;
}) {
  const gt = useSafeGT();
  const [expandedSkills, setExpandedSkills] = useState<ReadonlySet<BuiltInSkillName>>(
    () => new Set(),
  );
  if (props.skillNames.length === 0) return null;

  const toggleSkillDisclosure = (name: BuiltInSkillName) => {
    setExpandedSkills((current) => {
      const next = new Set(current);
      if (next.has(name)) next.delete(name);
      else next.add(name);
      return next;
    });
  };

  const skillValues = (name: BuiltInSkillName) =>
    props.targets.map((target) => {
      const projectId = target.projectId;
      const override =
        projectId === null
          ? undefined
          : target.environment.serverConfig.settings.projectSettingsOverrides[projectId]
              ?.builtInSkills?.[name]?.enabled;
      return {
        enabled: resolveProjectBuiltInSkillEnabled(
          target.environment.serverConfig.settings,
          projectId,
          name,
        ),
        override,
      };
    });

  return (
    <SettingsSection title={gt("Built-in skills")}>
      {props.skillNames.map((name, skillIndex) => {
        const skill = localizedSkill(name, gt);
        const values = skillValues(skill.name);
        const skillReference = values[0];
        const skillMixed = values.some(
          (value) =>
            value.enabled !== skillReference?.enabled ||
            value.override !== skillReference?.override,
        );
        const projectValueLabel = skillMixed
          ? gt("Mixed")
          : skillReference?.override === undefined
            ? gt("Inherit")
            : skillReference.override
              ? gt("On")
              : gt("Off");

        return props.projectSelected ? (
          <SettingsDisclosure
            key={skill.name}
            icon="hammer"
            label={skill.title}
            description={skill.compactSubtitle}
            detail={projectValueLabel}
            expanded={expandedSkills.has(skill.name)}
            separated={skillIndex > 0}
            onToggle={() => toggleSkillDisclosure(skill.name)}
          >
            <View className="px-4 pt-3 pb-1">
              <Text className="text-xs text-foreground-muted">{skill.fullDescription}</Text>
            </View>
            {([undefined, true, false] as const).map((enabled, index) => (
              <SettingsChoiceRow
                key={String(enabled)}
                label={enabled === undefined ? gt("Inherit") : enabled ? gt("On") : gt("Off")}
                description={
                  enabled === undefined
                    ? gt("Follow the environment.")
                    : enabled
                      ? skill.projectDescription
                      : gt("Keep it out of this project's $ menu and turns.")
                }
                selected={!skillMixed && skillReference?.override === enabled}
                separated={index > 0}
                disabled={props.disabled}
                onPress={() =>
                  props.writeEach(
                    planMobileBuiltInSkillProjectPatch(props.targets, skill.name, enabled),
                  )
                }
              />
            ))}
          </SettingsDisclosure>
        ) : (
          <SettingsSwitchRow
            key={skill.name}
            icon="hammer"
            label={skill.title}
            subtitle={
              skillMixed ? `${gt("Mixed")} · ${skill.compactSubtitle}` : skill.compactSubtitle
            }
            value={skillMixed ? null : (skillReference?.enabled ?? null)}
            disabled={props.disabled}
            onValueChange={(enabled) =>
              props.writeEach(planMobileBuiltInSkillToggle(props.targets, skill.name, enabled))
            }
          />
        );
      })}
    </SettingsSection>
  );
}
