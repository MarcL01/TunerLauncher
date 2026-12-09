//! Undoing Inno Setup's x86 call/jump filter.
//!
//! Before compressing executables, Inno Setup rewrites the relative target of
//! each `CALL` (`E8`) and `JMP` (`E9`) instruction as an absolute address,
//! which compresses better. This module converts them back.
//!
//! The data is processed in 64 KiB blocks, and instructions that would cross a
//! block boundary are left alone. Only 32-bit operands whose high byte is
//! `00` or `FF` (small forward or backward jumps) are converted. When the
//! converted 24-bit value is negative, the high byte is inverted, which
//! restores the sign extension the encoder removed.

const BLOCK_LEN: usize = 0x10000;
const OPCODE_CALL: u8 = 0xE8;
const OPCODE_JMP: u8 = 0xE9;
const INSTRUCTION_LEN: usize = 5;

/// Restores the original relative addresses in a file's contents, in place.
pub(super) fn decode_call_instructions(data: &mut [u8]) {
    let mut position = 0;
    while position < data.len() {
        let opcode = data[position];
        let opcode_position = position;
        position += 1;

        if opcode != OPCODE_CALL && opcode != OPCODE_JMP {
            continue;
        }
        let left_in_block = BLOCK_LEN - opcode_position % BLOCK_LEN;
        if left_in_block < INSTRUCTION_LEN {
            continue;
        }
        let Some(operand) = data.get_mut(position..position + 4) else {
            break; // A truncated operand at the end of the file stays as it is.
        };
        position += 4;

        if operand[3] != 0x00 && operand[3] != 0xFF {
            continue;
        }
        let absolute = u32::from_le_bytes([operand[0], operand[1], operand[2], 0]);
        let next_instruction = (position as u32) & 0x00FF_FFFF;
        let relative = absolute.wrapping_sub(next_instruction);
        operand[..3].copy_from_slice(&relative.to_le_bytes()[..3]);
        if relative & 0x0080_0000 != 0 {
            operand[3] = !operand[3];
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn restores_forward_calls() {
        // CALL to absolute 0x10 from an instruction ending at 5 is relative +0x0B.
        let mut data = [0xE8, 0x10, 0x00, 0x00, 0x00];
        decode_call_instructions(&mut data);
        assert_eq!(data, [0xE8, 0x0B, 0x00, 0x00, 0x00]);
    }

    #[test]
    fn restores_backward_jumps_with_sign_extension() {
        // JMP to absolute 0x02 from an instruction ending at 5 is relative -3.
        let mut data = [0xE9, 0x02, 0x00, 0x00, 0x00];
        decode_call_instructions(&mut data);
        assert_eq!(data, [0xE9, 0xFD, 0xFF, 0xFF, 0xFF]);
    }

    #[test]
    fn leaves_other_bytes_alone() {
        let original = [0x90, 0xE8, 0x01, 0x02, 0x03, 0x04, 0x90, 0xE8, 0x00];
        let mut data = original;
        decode_call_instructions(&mut data);
        // High byte 0x04 isn't 00/FF, and the last CALL is truncated.
        assert_eq!(data, original);
    }

    #[test]
    fn skips_instructions_that_cross_a_block_boundary() {
        let mut data = vec![0_u8; BLOCK_LEN + 8];
        let opcode = BLOCK_LEN - 4;
        data[opcode] = OPCODE_CALL;
        data[opcode + 1] = 0x10;
        let original = data.clone();
        decode_call_instructions(&mut data);
        assert_eq!(data, original);
    }
}
