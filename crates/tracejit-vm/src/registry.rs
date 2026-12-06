use tracejit_core::SkillIr;

use crate::ir;

pub fn approved_skill(id: &str) -> Option<SkillIr> {
    let mut skill = ir::skill(id)?;
    if let Some(version) = tracejit_core::skill_health_versions(id)
        .into_iter()
        .filter(|health| health.state == tracejit_core::LifecycleState::Active)
        .map(|health| health.version)
        .max()
    {
        skill.version = version;
    }
    if tracejit_core::template_approved(id, skill.version) {
        Some(skill)
    } else {
        None
    }
}
